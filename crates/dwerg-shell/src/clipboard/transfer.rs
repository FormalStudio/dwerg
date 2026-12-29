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

async fn timed<T>(operation: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    let mut operation = pin!(operation);
    let mut timer = pin!(Timer::after(Duration::from_secs(5)));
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
    timed(async {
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

pub async fn send(fd: OwnedFd, mut bytes: &[u8]) -> io::Result<()> {
    let file = File::from(fd);
    if file.metadata()?.is_file() {
        return (&file).write_all(bytes);
    }
    let writer = Async::new(file)?;
    timed(async {
        while !bytes.is_empty() {
            let n = writer.write_with(|mut file| file.write(bytes)).await?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            bytes = &bytes[n..];
        }
        Ok(())
    })
    .await
}
