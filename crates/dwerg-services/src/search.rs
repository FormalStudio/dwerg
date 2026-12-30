//! What apps have to find: the search providers of `org.gnome.Shell.SearchProvider2`, each said by a file of its app. They
//! are asked side by side, and whoever takes long comes after the others or not at all.

use std::{
    collections::{HashMap, HashSet},
    future::poll_fn,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::Poll,
    time::Duration,
};

use async_io::Timer;
use futures_lite::{FutureExt, future::or};
use zbus::{
    Connection, Message,
    zvariant::{DynamicType, OwnedValue},
};

use crate::{
    apps::{data_folders, groups, text},
    bus,
};

/// How long a text has to stay as it is. A word that is typed at once is one question.
const PAUSE: Duration = Duration::from_millis(50);
/// Until then answers wait for each other, so that they come in the user's order.
const TOGETHER: Duration = Duration::from_millis(150);
/// Longer than an app needs to start, since the first question starts its process.
const LIMIT: Duration = Duration::from_secs(3);
/// How many results are shown of one.
const MOST: usize = 5;

const INTERFACE: &str = "org.gnome.Shell.SearchProvider2";

/// Something that can be asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    /// The id of its app.
    pub app: String,
    /// Whether it is asked when the user has said nothing of it.
    pub on: bool,
    name: String,
    path: String,
}

/// The folders with the files that say who can be asked, the one that wins first.
pub fn folders(variable: impl Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    data_folders("gnome-shell/search-providers", variable)
}

/// Who can be asked, by the ids of their apps. This reads files, so it belongs on a thread that may wait.
pub fn read(folders: &[PathBuf]) -> Vec<Provider> {
    let mut seen = HashSet::new();
    let mut found: Vec<Provider> = Vec::new();
    for folder in folders {
        let mut files: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path()).collect();
        files.sort();
        for file in files.iter().filter(|file| file.extension().is_some_and(|kind| kind == "ini")) {
            if !file.file_name().is_some_and(|name| seen.insert(name.to_owned())) {
                continue;
            }
            match provider(file) {
                Some(new) if found.iter().all(|other| other.app != new.app) => found.push(new),
                Some(_) => {}
                None => tracing::warn!("{} names no search provider", file.display()),
            }
        }
    }
    found.sort_by(|a, b| a.app.cmp(&b.app));
    found
}

fn provider(file: &Path) -> Option<Provider> {
    let text = text(file).ok()?;
    let groups = groups(&text);
    let of = groups.get("Shell Search Provider")?;
    // The first version had another interface.
    if of.get("Version")?.parse::<u32>().ok()? < 2 {
        return None;
    }
    let get = |key| of.get(key).filter(|value| !value.is_empty()).map(|value| (*value).to_owned());
    let app = get("DesktopId")?;
    Some(Provider {
        app: app.strip_suffix(".desktop").unwrap_or(&app).to_owned(),
        on: of.get("DefaultDisabled") != Some(&"true"),
        name: get("BusName")?,
        path: get("ObjectPath")?,
    })
}

/// What a provider has found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Its best results.
    pub hits: Vec<Hit>,
    /// How many others there are, which its app shows.
    pub others: usize,
}

/// One result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// What the provider calls it.
    pub id: String,
    /// Its name for the user.
    pub name: String,
    /// More about it, or nothing.
    pub description: String,
    /// What choosing it puts on the clipboard.
    pub copies: Option<String>,
}

/// The words of a text, as a provider wants them.
pub fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(ToOwned::to_owned).collect()
}

/// The text of the last answer of a provider, and all that it found.
type Last = HashMap<String, (String, Vec<String>)>;

/// The way to all of them. A clone knows the same answers.
#[derive(Clone, Debug)]
pub struct Search {
    bus: Option<Connection>,
    last: Arc<Mutex<Last>>,
    /// A provider that has said nothing by then is left out.
    pub limit: Duration,
}

impl Default for Search {
    fn default() -> Self {
        Self { bus: None, last: Arc::default(), limit: LIMIT }
    }
}

impl Search {
    /// On another bus than the user's.
    pub fn on(bus: Connection) -> Self {
        Self { bus: Some(bus), ..Self::default() }
    }

    /// Forgets what was found, once the user looks for something else.
    pub fn forget(&self) {
        self.last.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    /// What a provider finds, or nothing if it finds nothing, fails or takes too long. To drop this takes the question back.
    pub fn ask(&self, of: &Provider, text: &str) -> impl Future<Output = Option<Found>> + Send + use<> {
        let (this, of, text) = (self.clone(), of.clone(), text.trim().to_owned());
        async move {
            Timer::after(PAUSE).await;
            let answer = async { Some(this.find(&of, &text).await) };
            let late = async {
                Timer::after(this.limit).await;
                None
            };
            match or(answer, late).await {
                Some(Ok(found)) => found.filter(|found| !found.hits.is_empty()),
                Some(Err(error)) => {
                    tracing::debug!("{} finds nothing: {}", of.app, bus::name_of(&error));
                    None
                }
                None => {
                    tracing::debug!("{} takes too long to find something", of.app);
                    None
                }
            }
        }
    }

    async fn find(&self, of: &Provider, text: &str) -> zbus::Result<Option<Found>> {
        let last = || self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let words = words(text);
        let before = last().get(&of.app).filter(|(before, _)| text.starts_with(&**before)).cloned();
        let answer = match before {
            Some((before, ids)) if before == text => Ok(ids),
            Some((_, ids)) => self.call(of, "GetSubsearchResultSet", &(ids, &words)).await?.body().deserialize(),
            None => self.call(of, "GetInitialResultSet", &(&words,)).await?.body().deserialize(),
        };
        let ids: Vec<String> = answer?;
        if ids.is_empty() {
            // Some find nothing before the third letter, so more of the text is a new question.
            last().remove(&of.app);
            return Ok(None);
        }
        last().insert(of.app.clone(), (text.to_owned(), ids.clone()));
        let best = &ids[..ids.len().min(MOST)];
        let said = self.call(of, "GetResultMetas", &(best,)).await?;
        let said: Vec<HashMap<String, OwnedValue>> = said.body().deserialize()?;
        let hits: Vec<_> = said.iter().filter_map(Hit::read).filter(|hit| best.contains(&hit.id)).collect();
        Ok(Some(Found { hits, others: ids.len() - best.len() }))
    }

    /// Has the app do what choosing a result does.
    pub async fn activate(&self, of: &Provider, hit: &str, text: &str) -> zbus::Result<()> {
        // The time of the press is one of X11's, which a Wayland session has none of.
        self.call(of, "ActivateResult", &(hit, words(text), 0_u32)).await.map(drop)
    }

    /// Has the app show all that it finds.
    pub async fn launch(&self, of: &Provider, text: &str) -> zbus::Result<()> {
        self.call(of, "LaunchSearch", &(words(text), 0_u32)).await.map(drop)
    }

    async fn call<B>(&self, of: &Provider, method: &str, body: &B) -> zbus::Result<Message>
    where
        B: serde::Serialize + DynamicType + Sync,
    {
        let bus = match &self.bus {
            Some(bus) => bus.clone(),
            None => bus::session().await?,
        };
        bus.call_method(Some(&*of.name), &*of.path, Some(INTERFACE), method, body).await
    }
}

impl Hit {
    fn read(said: &HashMap<String, OwnedValue>) -> Option<Self> {
        let text = |key| said.get(key).and_then(|value| <&str>::try_from(value).ok()).map(ToOwned::to_owned);
        Some(Self {
            id: text("id")?,
            name: text("name").filter(|name| !name.trim().is_empty())?,
            description: text("description").unwrap_or_default(),
            copies: text("clipboardText"),
        })
    }
}

/// What somebody who is asked says in the end, if anything.
pub type Question<T> = Pin<Box<dyn Future<Output = Option<T>> + Send>>;

/// The answers to several questions. Those that come soon come together and in the order of the questions, and each of the
/// others when it is there. To drop this takes all questions back.
pub struct Answers<T> {
    open: Vec<(usize, Question<T>)>,
    here: Vec<(usize, T)>,
    together: Option<Timer>,
}

impl<T: Unpin> Answers<T> {
    /// Asks all of them.
    pub fn new(questions: impl IntoIterator<Item = Question<T>>) -> Self {
        Self {
            open: questions.into_iter().enumerate().collect(),
            here: Vec::new(),
            together: Some(Timer::after(TOGETHER)),
        }
    }

    /// The next ones. The first come after a moment also when they are none, and nothing when nobody has more to say.
    pub async fn next(&mut self) -> Option<Vec<T>> {
        poll_fn(|cx| {
            let here = &mut self.here;
            self.open.retain_mut(|(at, question)| match question.poll(cx) {
                Poll::Pending => true,
                Poll::Ready(answer) => {
                    here.extend(answer.map(|answer| (*at, answer)));
                    false
                }
            });
            if let Some(together) = &mut self.together {
                if !self.open.is_empty() && together.poll(cx).is_pending() {
                    return Poll::Pending;
                }
                self.together = None;
            } else if self.here.is_empty() {
                return if self.open.is_empty() { Poll::Ready(None) } else { Poll::Pending };
            }
            self.here.sort_by_key(|(at, _)| *at);
            Poll::Ready(Some(self.here.drain(..).map(|(_, answer)| answer).collect()))
        })
        .await
    }

    /// Whether somebody may still say something.
    pub fn is_open(&self) -> bool {
        !self.open.is_empty()
    }
}
