//! Files of a test as pictures on the web. It is a module by itself, as not every test that has the support shows any:
//!
//! ```ignore
//! #[path = "../support/pictures.rs"]
//! mod pictures;
//!
//! let pictures = Pictures::serve();
//! screenshot.images[0].url = pictures.show(Path::new("tests/pictures/one.png"));
//! app.icon = Some(Icon::Web(pictures.show(Path::new("tests/pictures/icon.png"))));
//! ```
//!
//! The kit keeps what it downloads in `ND_APP_DATA_DIR`. The test sets that to a folder of its own before the process begins,
//! or each run leaves its pictures in the cache of the user.

use nd::components::media::{DecodeRequest, ImageFit, ImagePipeline, ImageSource};
use std::{
    io::{BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

/// A web server on this machine that has only the files that were shown.
pub struct Pictures {
    address: SocketAddr,
    files: Arc<Mutex<Vec<PathBuf>>>,
}

impl Pictures {
    /// Starts it. It ends with the process.
    pub fn serve() -> Self {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let pictures = Self { address: server.local_addr().unwrap(), files: Arc::default() };
        let files = pictures.files.clone();
        thread::spawn(move || {
            for stream in server.incoming().flatten() {
                let files = files.clone();
                // Who asked can be gone again, and then there is nobody to tell.
                thread::spawn(move || answer(stream, &files));
            }
        });
        pictures
    }

    /// The address of a file, once the kit has downloaded it: from then on it shows as fast as the file would.
    pub fn show(&self, file: &Path) -> String {
        let file = file.canonicalize().unwrap();
        let at = {
            let mut files = self.files.lock().unwrap();
            files.iter().position(|known| *known == file).unwrap_or_else(|| {
                files.push(file.clone());
                files.len() - 1
            })
        };
        let url = format!("http://{}/{at}", self.address);
        let (tell, told) = mpsc::channel();
        let request = DecodeRequest::at(ImageSource::url(url.clone()), 16., 16., 1., ImageFit::Contain);
        ImagePipeline::global().load(request, move |result| drop(tell.send(result.map(drop))));
        let result = told.recv_timeout(Duration::from_secs(60)).unwrap();
        assert!(result.is_ok(), "{}: {result:?}", file.display());
        url
    }
}

fn answer(mut stream: TcpStream, files: &Mutex<Vec<PathBuf>>) -> std::io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    let asked = lines.next().transpose()?.unwrap_or_default();
    while lines.next().transpose()?.is_some_and(|line| !line.is_empty()) {}
    let at = asked.split(' ').nth(1).and_then(|path| path.strip_prefix('/')?.parse::<usize>().ok());
    let file = at.and_then(|at| files.lock().unwrap().get(at).cloned());
    let (status, body) = match file {
        Some(file) => ("200 OK", std::fs::read(file)?),
        None => ("404 Not Found", Vec::new()),
    };
    write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
    stream.write_all(&body)
}
