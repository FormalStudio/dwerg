//! A stalled owner or reader must not hold up the shell or keep a transfer alive forever.

use std::{
    fs::File,
    future::poll_fn,
    io::{self, PipeReader, Read, Write},
    os::fd::OwnedFd,
    pin::pin,
    task::Poll,
    time::Duration,
};

use async_io::{Async, Timer};

use super::history::LIMIT;

/// How long the other side can do nothing.
const PATIENCE: Duration = Duration::from_secs(5);

async fn timed<T>(patience: Duration, operation: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    let mut operation = pin!(operation);
    let mut timer = pin!(Timer::after(patience));
    poll_fn(|cx| {
        if timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
        }
        operation.as_mut().poll(cx)
    })
    .await
}

pub async fn read(pipe: PipeReader) -> io::Result<Vec<u8>> {
    let reader = Async::new(pipe)?;
    timed(PATIENCE, async {
        let mut bytes = Vec::new();
        let mut chunk = [0; 16384];
        loop {
            let n = reader.read_with(|mut pipe| pipe.read(&mut chunk)).await?;
            if n == 0 {
                return Ok(bytes);
            }
            if bytes.len() + n > LIMIT {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            bytes.extend_from_slice(&chunk[..n]);
        }
    })
    .await
}

pub async fn send(fd: OwnedFd, bytes: &[u8]) -> io::Result<()> {
    send_with(PATIENCE, fd, bytes).await
}

async fn send_with(patience: Duration, fd: OwnedFd, mut bytes: &[u8]) -> io::Result<()> {
    let file = File::from(fd);
    if file.metadata()?.is_file() {
        return (&file).write_all(bytes);
    }
    let writer = Async::new(file)?;
    // A picture of a large display takes a slow reader longer than this, so the time counts from what it took last.
    while !bytes.is_empty() {
        let n = timed(patience, writer.write_with(|mut file| file.write(bytes))).await?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[n..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn a_slow_reader_gets_all_of_a_large_picture_and_one_that_stops_is_left() {
        const LIMIT: Duration = Duration::from_millis(400);
        let picture = vec![7; 1 << 20];
        let (mut out, into) = io::pipe().unwrap();
        let reader = thread::spawn(move || {
            let (mut all, mut chunk) = (0, vec![0; 1 << 17]);
            loop {
                thread::sleep(Duration::from_millis(100));
                match out.read(&mut chunk).unwrap() {
                    0 => return all,
                    n => all += n,
                }
            }
        });
        async_io::block_on(send_with(LIMIT, into.into(), &picture)).unwrap();
        assert_eq!(reader.join().unwrap(), picture.len());
        let (_out, into) = io::pipe().unwrap();
        let stopped = async_io::block_on(send_with(LIMIT, into.into(), &picture)).unwrap_err();
        assert_eq!(stopped.kind(), io::ErrorKind::TimedOut);
    }
}
