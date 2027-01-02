//! FFmpeg as an encoder: the pictures go in through a pipe, and each packet comes out as soon as it is done.

use std::{
    io::{self, BufReader, Read, Write},
    process::{self, ChildStdin, Command, Stdio},
    sync::mpsc::Sender,
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{OFlags, fcntl_setfl},
};

use crate::{
    Heard, RATE,
    encode::{COARSE, KEYS, Kind},
    h264,
    picture::Picture,
};

pub(crate) struct Child {
    process: process::Child,
    input: Option<ChildStdin>,
    reads: Option<JoinHandle<()>>,
}

impl Child {
    pub fn new(kind: &Kind, (width, height): (usize, usize), tell: &Sender<Heard>) -> Result<Self> {
        let mut command = Command::new("ffmpeg");
        command.args(["-nostdin", "-loglevel", "error"]);
        if let Kind::Vaapi(path) = kind {
            command.args(["-vaapi_device", path]);
        }
        let (size, rate) = (format!("{width}x{height}"), RATE.to_string());
        command.args(["-probesize", "32", "-analyzeduration", "0"]);
        command.args(["-f", "rawvideo", "-pixel_format", "yuv420p", "-video_size", &size, "-framerate", &rate]);
        command.args([
            "-color_range",
            "tv",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
        ]);
        command.args(["-i", "pipe:0"]);
        let (keys, coarse) = (KEYS.to_string(), COARSE.to_string());
        // None of them may wait for the next picture.
        match kind {
            Kind::Vaapi(_) => command.args(["-vf", "format=nv12,hwupload", "-c:v", "h264_vaapi", "-async_depth", "1"]),
            Kind::Nvenc => command.args(["-c:v", "h264_nvenc", "-preset", "p2", "-tune", "ull", "-delay", "0"]),
            Kind::X264 | Kind::OpenH264 => {
                command.args(["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency"])
            }
        };
        match kind {
            Kind::Vaapi(_) => command.args(["-rc_mode", "CQP", "-qp", &coarse]),
            Kind::Nvenc => command.args(["-rc", "constqp", "-qp", &coarse]),
            Kind::X264 | Kind::OpenH264 => command.args(["-crf", "20"]),
        };
        command.args(["-g", &keys, "-bf", "0", "-fps_mode", "passthrough"]);
        // Says how long each packet is, so it is known to be whole without the next one.
        command.args(["-flush_packets", "1", "-flvflags", "no_duration_filesize", "-f", "flv", "pipe:1"]);
        Self::start(&mut command, tell)
    }

    /// Runs what takes pictures at its input and has an FLV file as its output.
    pub fn start(command: &mut Command, tell: &Sender<Heard>) -> Result<Self> {
        let mut process = command.env_remove("WAYLAND_SOCKET").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let (input, output) = (process.stdin.take(), process.stdout.take());
        let mut child = Self { process, input, reads: None };
        let input = child.input.as_ref().context("no input")?;
        fcntl_setfl(input, OFlags::NONBLOCK)?;
        let (mut output, tell) = (BufReader::new(output.context("no output")?), tell.clone());
        let thread = std::thread::Builder::new().name("film-packets".into());
        child.reads = Some(thread.spawn(move || {
            let result = packets(&mut output, |data, is_key| tell.send(Heard::Packet(data, is_key)).is_ok());
            if let Err(error) = result {
                tracing::warn!("what the encoder sent makes no sense: {error:#}");
            }
            tell.send(Heard::Silent).ok();
        })?);
        Ok(child)
    }

    pub fn push(&mut self, picture: &Picture) -> Result<()> {
        let input = self.input.as_mut().context("the encoder is at its end")?;
        picture.planes.iter().try_for_each(|plane| send(input, plane))
    }

    /// It sends what it still has and ends.
    pub fn finish(&mut self) {
        self.input = None;
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        self.process.kill().ok();
        self.process.wait().ok();
        // Once this has ended, nothing of this encoder comes to whoever takes the next one.
        if let Some(reads) = self.reads.take() {
            reads.join().ok();
        }
    }
}

/// Writes to a pipe that does not block. Fails when the other end takes nothing for two seconds, so that what waits for the
/// writer can not wait for ever.
pub fn send(input: &mut ChildStdin, mut bytes: &[u8]) -> Result<()> {
    let limit = Instant::now() + Duration::from_secs(2);
    while !bytes.is_empty() {
        match input.write(bytes) {
            Ok(0) => bail!("encoder closed its input"),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                let left = limit.saturating_duration_since(Instant::now()).try_into()?;
                ensure!(poll(&mut [PollFd::new(&*input, PollFlags::OUT)], Some(&left))? > 0, "encoder stalled");
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Reads the packets of an FLV file with nothing but H.264 in it, until its end or until `take` wants no more.
fn packets(from: &mut impl Read, mut take: impl FnMut(Vec<u8>, bool) -> bool) -> Result<()> {
    const VIDEO: u8 = 9;
    let mut head = [0; 9 + 4];
    from.read_exact(&mut head)?;
    ensure!(head.starts_with(b"FLV"), "this is no FLV");
    let mut sets = Vec::new();
    let mut tag = [0; 11];
    loop {
        match from.read_exact(&mut tag) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            result => result?,
        }
        let length = u32::from_be_bytes([0, tag[1], tag[2], tag[3]]) as usize;
        // The length is there again after it.
        let mut body = vec![0; length + 4];
        from.read_exact(&mut body)?;
        body.truncate(length);
        // The kind of picture and the codec, then what it is, and three bytes for the order of pictures.
        let (VIDEO, Some((&[first, what, _, _, _], data))) = (tag[0], body.split_first_chunk()) else { continue };
        match what {
            0 => sets = h264::sets(data).context("no parameter sets")?,
            1 => {
                let is_key = first >> 4 == 1;
                let mut packet = if is_key { sets.clone() } else { Vec::new() };
                h264::from_lengths(data, &mut packet);
                if !take(packet, is_key) {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::mpsc;

    use openh264::{decoder::Decoder, formats::YUVSource};

    use super::*;
    use crate::picture::Part;

    fn tag(kind: u8, body: &[u8]) -> Vec<u8> {
        let length = (body.len() as u32).to_be_bytes();
        [&[kind, length[1], length[2], length[3], 0, 0, 0, 0, 0, 0, 0], body, &[0; 4]].concat()
    }

    /// A file with one packet.
    pub fn flv() -> Vec<u8> {
        let sets = h264::record(&[0x67, 66, 0, 40], &[0x68, 1]);
        let sets = tag(9, &[&[0x17, 0, 0, 0, 0][..], &sets].concat());
        [&b"FLV\x01\x01\0\0\0\x09\0\0\0\0"[..], &sets, &tag(9, &[0x17, 1, 0, 0, 0, 0, 0, 0, 2, 0x65, 7])].concat()
    }

    #[test]
    fn packets_are_read_out_of_an_flv() {
        let sets = h264::record(&[0x67, 66, 0, 40], &[0x68, 1]);
        let file = [
            b"FLV\x01\x01\0\0\0\x09\0\0\0\0".to_vec(),
            tag(18, b"about"),
            tag(9, &[&[0x17, 0, 0, 0, 0][..], &sets].concat()),
            tag(9, &[0x17, 1, 0, 0, 0, 0, 0, 0, 2, 0x65, 7, 0, 0, 0, 1, 0x65]),
            tag(9, &[0x27, 1, 0, 0, 0, 0, 0, 0, 2, 0x41, 8]),
        ];
        let mut all = Vec::new();
        packets(&mut file.concat().as_slice(), |data, is_key| {
            all.push((data, is_key));
            true
        })
        .unwrap();
        let key =
            [&[0, 0, 0, 1, 0x67, 66, 0, 40][..], &[0, 0, 0, 1, 0x68, 1], &[0, 0, 0, 1, 0x65, 7], &[0, 0, 0, 1, 0x65]];
        assert_eq!(all, [(key.concat(), true), (vec![0, 0, 0, 1, 0x41, 8], false)]);
    }

    #[test]
    #[ignore = "needs FFmpeg with x264, which the container does not have"]
    fn ffmpeg_sends_each_picture_before_it_gets_the_next() {
        let (tell, heard) = mpsc::channel();
        let size = (640, 480);
        let mut child = Child::new(&Kind::X264, size, &tell).unwrap();
        let mut decoder = Decoder::new().unwrap();
        for step in 0..5 {
            let mut picture = Picture::new(Part::whole(size));
            picture.planes[0].fill(40 + step * 30);
            child.push(&picture).unwrap();
            let Ok(Heard::Packet(data, is_key)) = heard.recv_timeout(Duration::from_secs(10)) else {
                panic!("nothing for picture {step}")
            };
            assert_eq!(is_key, step == 0);
            let shown = decoder.decode(&data).unwrap().unwrap();
            assert!(shown.y()[640 * 200 + 300].abs_diff(40 + step * 30) < 3);
        }
        child.finish();
        assert!(matches!(heard.recv_timeout(Duration::from_secs(10)), Ok(Heard::Silent)));
    }
}
