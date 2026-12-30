# Store

Find something to install on this computer. Every app, picture and category comes from a source the
machine already has. There is no Dwerg catalogue to download. See [the decisions](../../DISTRO.md#the-app-store).

## Window

```
   Search                 Explore   Installed   Updates             Settings   Close

   Featured
   ┌──────────────────────────────────────────────────────────────────────┐
   │  Icon    App name                    First picture                   │
   │          What it does                                                │
   │          View app                                                    │
   └──────────────────────────────────────────────────────────────────────┘
   Categories
   Graphics             Music             Office             Utilities
   More apps
   Icon    Name and summary                Icon    Name and summary
```

Open at 1040 × 760 logical pixels, minimum 360 × 420. The Adwaita header owns the window buttons.
Use the system search field and a single choice for the three destinations. Below 660 use a pop-up
choice. Back returns to the list the app came from, including the query, visible batches and scroll position. Ctrl+F searches, Ctrl+comma
opens settings, Escape and Alt+Left go back. Tab follows the reading order. Icon buttons have names.
The scroll view fades to the window colour over 16 px at each end, with enough padding to show the
first and last controls in full.

Centre content at up to 896 px wide with 32 px side margins, 16 below 660. Leave 24 between
sections, 12 between neighbours and 4 between a title and its summary. The desktop supplies
the palette, accent and UI face. App name 26 bold, section 18 bold, row name 15 bold,
copy 15 regular and secondary information 13 regular. Use the monospace face for PKGBUILD.
No automatic slide show. Page changes, search and progress updates take 0 ms of added motion.
Native controls use the desktop motion setting. Pictures stay still even with motion on.

## Finding an app

* **Explore.** Give the first app with a picture space for the picture beside the name. The
  caption and action live on a plain surface so a white screenshot and a dark one work equally
  well. Stack at narrow widths. With no pictures use the icon and summary. Never feature a
  hand-picked id. Group the catalogue by its own categories and omit empty sections. Open a
  category to see just its apps. The first picture gets 216 px in height, 168 when stacked.
  App icons are 72 px here and on the detail page, 44 in lists. Centre fallback symbols at
  80% of the same size so the name, summary and version share one left edge.
  Boxed groups have a 14 px radius.
* **Search.** Each edit replaces the local results. After 140 ms, ask the remote sources for the latest edit.
  Only the current query may deliver a result. Keep an open remote entry through a failed or declined change until a fresh copy arrives.
  Keep the field open even when empty. Show a search prompt until the first word. A miss names the query and offers a way to clear it.
  Results, categories and Installed use the same rows. One entry per app, even with several
  sources. Show more in batches of 24 so a large repository does not become a window full of controls.
* **App.** Icon, full name, summary. Show the selected source and version, and a choice if
  another source carries it. Changing source changes the action, size and version together.
  Give the scope of the change beside Install. Direct Flatpak installs use the selected
  remote's installation. FormalSpec installs for everyone even when the entry belongs to a
  user's list. Name the resolved list, its key and file. Say once that FormalSpec commits the
  change, applies it and pushes it. With FormalSpec on, all sources, including AUR and other Flatpak remotes,
  go through the spec. Keep Install disabled while the worker checks the offers.
  For a refused offer, leave the source choice available and replace the plan with the reason
  and “Your spec stays unchanged.” Use the catalogue name for a Flatpak. Add “(user)” or
  “(system)” only when both installations have a remote with the same name.
  Keep the whole reference for the operation.
  If a change times out, say that it may still be running and offer Refresh to check the result.
  After a successful install, select the installed copy even if it belongs to another installation.
  Show the picture at its own aspect,
  up to 320 px high (190 below 660), with Previous and Next when there are several. Then the description, licence, size, rating
  and releases where known. Leave out missing facts.
* **AUR.** Review PKGBUILD opens the recipe before any build. Show all the text, then Build
  and install or Cancel. Withhold approval if PKGBUILD is missing or empty, or if any file
  cannot be shown, with one exception. FormalSpec lets the user approve a non-text file
  other than PKGBUILD or an `.install` script by name, byte count and SHA-256. List it
  outside the source boxes. Say that Store can’t show its contents here and that the build
  can still use it. FormalSpec checks the file against the reviewed hash. A direct build
  refuses such a file. Name each unreadable file. Cancel or Escape declines the build.
  Keep the decision in the foreground.
* **Review root privileges.** Before installing, FormalSpec can ask about files in the built
  packages that were absent from the recipe review. Use the same full-window review. Explain
  what installing the files allows. Group by package, showing name, version, archive name and
  hash. For each file show the full path, FormalSpec’s reason, mode and owner. Show a link’s
  destination and any supplied text, including the unit a link starts. With neither, show
  the byte count and SHA-256. For a directory show the total file count, byte count and
  SHA-256 alongside the supplied list, even if it omits names. Treat all values as plain
  text. Keep the engine’s visible escapes, and preserve tabs and line breaks in selectable
  monospace text. Wrap long lines.
  Show every item expanded in one named scroll area. Tab reaches it and both buttons.
  Use the arrow keys, Page Up, Page Down, Home and End to read the list. Keep Cancel and
  Install below the scroll area. Focus Cancel on opening. Escape and closing the window
  also decline. Install has no default shortcut. Its one answer covers exactly the list
  shown. A new question replaces the entire list and starts again at the top with Cancel
  focused, even when only the package hash changed.
* **Answering a transaction question.** Focus Cancel each time. It works immediately.
  Keep Build and install or Install disabled until the question has been visible in
  the active window for 500 ms. Start when the first frame showing the question reaches
  the screen. If the window loses focus or becomes hidden, disable approval and discard
  unfinished presses. Start the full delay again when the question returns to view in
  the active window. Use the usual disabled style without a countdown. Reduced motion
  keeps the same delay with no animation.
  Approve on release only if the mouse button, finger or key went down after the delay
  on this question. Neither button accepts a press that began on another question.
  Ignore key repeats, including Enter, Space and Escape.
  The interval follows desktop Firefox’s [extension installation prompt][extension-prompt],
  which uses the [notification delay][notification-delay] of [500 ms][notification-pref].
* **Installed.** Start with desktop apps. The Other packages filter shows the remaining
  installed packages, including libraries. Open an app at its installed source.
  Remove opens the system confirmation with Cancel as the default. Say whether the package
  manager removes it directly or FormalSpec commits the removal, applies it and pushes it.
  For an app declared elsewhere, refuse removal and show the file to edit. On Cancel return
  focus to Remove. Leave navigation and window closing available during the ownership check.
  Discard an answer after the user leaves.
* **Updates.** Use the same list as Settings. Show the app, old version and new version and
  show Update on independent AUR and Flatpak rows. For either engine, group repository
  packages in one surface with 16 px padding. Put Update system beside the group title.
  List the packages below it with native separators and 14 px gaps. The action covers all
  of them, including the ones beyond the first 24 rows. Check ownership for the whole page
  in one call. A refused row gives the reason in place of its Update button. When two or more
  actions are available, Update all covers all batches. Call it Update others if any row
  was refused. Explain which updates FormalSpec commits, applies and pushes. Say when everything is up to date and offer to check again.

## Changes

Keep the active operation visible while browsing. Give its name and current step, progress
as a bar and percentage where measured and Cancel while possible. With reduced motion on, use
the step alone until the worker has a number to show. Wait for the worker to stop before accepting a new
change. On success refresh the catalogue. Keep Undo available after a FormalSpec install.
Its banner explains that Undo commits the removal. The engine applies and pushes the commit.
Distinguish a local commit that still needs a push from one awaiting an administrator’s apply. Dismiss closes the
banner without changing the app. A failed operation names the app and offers Try again,
including after going offline. When package lists are out of date, Refresh checks the
sources and opens Updates so the user can update the system. An offline FormalSpec install
leaves the spec unchanged, even for a cached package. An offline removal succeeds and
the banner says that FormalSpec saved the change locally but could not push the commit.
A build failure offers Open log too. Cancel changes to Cancelling only when accepted.
The worker reports the outcome. When a batch fails before identifying an app, name system
packages if the batch contains any. Otherwise say the updates could not be installed.
Keep the title and explanation separate. The title, native action buttons, close control
and wrapping explanation share one banner surface. Tab shows the native button focus ring.

After a partial change, name what changed and what could not finish. Use the refreshed
catalogue to identify outstanding updates. Keep the banner short for a large batch by
giving names and a count of the rest. Offer the recovery for the underlying error. Try
again only submits outstanding updates, even when the first batch spanned several sources.

The session bus hands the second launch to the existing Store. Closing during a change
hides the window and keeps the worker and view alive. Reactivating, reaching a question
or finishing the change brings back the same view. While reviewing the recipe, wait for
an explicit answer. Closing the review of built files declines installation.
Tab reaches each banner action. Enter and Space activate it.

**Settings** uses the machine default on first launch. Use FormalSpec is unavailable without
a configured spec. While on, choose Automatic, This machine or This user and the file for new entries.
Automatic uses the user's list when the account has modules and the machine list otherwise.
Show the resolved list next to Install. The file must end in `.star` and be relative to the spec folder, with
`apps.star` as the default. For a missing file offer Create file before saving. It runs
`fspec app init --file <path>` only on request. After creation, remind the user to commit both files and load the module.
While off, hide those fields. Save settings writes the changes
through the store to Dwerg's settings. Back discards the draft. Let the user leave during
file checks, creation and saving. Only the current request can change the page or show an
error. Explain an unusable spec both here and next to the disabled Install button.

**Loading, empty, offline.** While reading the sources show a short status. If the machine has
no apps to offer, let the user refresh. When offline, keep local information visible and offer
to try again. Give the source name and reason room to wrap below the short title,
including at 360 px. A failure to read a source is distinct from a successful empty search.

## Checking the views

Run `cargo test --locked -p dwerg-store-app` on the Linux builder. Set `STORE_SHOTS` to an
absolute output directory under `artifacts/` to choose where to write the pictures. The default is `artifacts/store-shots`. Compare decoded pixels with
`tests/golden/store/<architecture>`. With `DWERG_BLESS=1`, stage the pictures under
`artifacts/blessed/store/<architecture>` for review. Set `STORE_SHOTS_ONLY` to a
comma-separated list of screen names to capture just those at both widths. A missing
renderer or set of pictures fails the test. It renders in both
schemes with motion reduced, at 1040 px and at 360 px for the principal pages. The fixture
uses local wallpaper thumbnails in place of remote pictures. The headless renderer is a
locked test dependency. After fetching dependencies, `apps/dwerg-store/tests/film/run`
runs just the picture test offline. Staging skips comparison. Inspect the staged pictures,
copy the accepted set into the architecture folder and run again without `DWERG_BLESS`.

## Needs from the backend

The view uses `Store::open`, `Store::search`, `Store::save`, `updates` and the transaction
stream. `Store::undo` takes the offer from the installation. Because the engine reads the
current preferences, saving a different destination retires this action. The application
has no second path for editing the spec or calling the package managers.

With FormalSpec enabled, `Store::search` also asks `fspec search` and merges its results
with the configured sources. When the saved engine changes, run the current query again.
All the operations above are available through the backend.

These contracts are now available. The methods on Store can block and run on the worker.

```rust
pub struct BuildScript {
    pub package: String,
    pub files: Vec<(String, String)>,
    pub not_text: Vec<NotText>,
    pub unreadable: Vec<String>,
}
pub enum Removal { Direct, FormalSpec, Declared(String), Unmanaged }
impl BuildScript {
    pub fn is_shown(&self) -> bool;
}
impl Transaction {
    pub fn answer(&self, question: QuestionId, yes: bool) -> bool;
    pub fn outcome(&self) -> Option<Outcome>;
    pub fn is_unpushed(&self) -> bool;
    pub fn engine(&self) -> EngineKind;
    pub fn cancel(&self) -> bool;
}
impl Store {
    pub fn scope(&self, offer: &OfferId) -> Result<Scope, Error>;
    pub fn update_refusals(&self, offers: &[OfferId]) -> Vec<(OfferId, Error)>;
    pub fn removal(&self, offer: &Offer) -> Result<Removal, Error>;
    pub fn spec_file_exists(&self, file: &str) -> Result<bool, Error>;
    pub fn init_spec_file(&self, file: &str) -> Result<(), Error>;
}
```

Check offers on a worker and ignore replies for a previous page or catalogue.
`Error::Partly { done: Vec<String>, error: Box<Error> }` carries the changed names
and the error that ended the transaction. An install rechecks the offer when it starts.

Include the name of every unreadable file. Require a nonempty PKGBUILD and an empty
`unreadable` list. Only FormalSpec supplies `not_text` entries. Use those fields
directly so that a file’s contents can never pass for a notice about missing text.
Keep the ID from `Event::Question` with that review and its controls. An answer counts
once and only for that ID. A yes to `Question::Build` never answers `Question::Built`.
An accepted cancellation returns true. Declared carries
the declaring file. Unmanaged means the app was installed outside the spec. Refuse both
cases while FormalSpec is on. Recheck ownership when executing a removal. Resolve Automatic to
Machine or User. Check and initialise custom paths relative to the configured spec.

[extension-prompt]: https://github.com/mozilla-firefox/firefox/blob/a4659fd0471869d7cd890de346b90f9efad642bb/browser/modules/ExtensionsUI.sys.mjs#L704-L713
[notification-delay]: https://github.com/mozilla-firefox/firefox/blob/a4659fd0471869d7cd890de346b90f9efad642bb/toolkit/modules/PopupNotifications.sys.mjs#L2040-L2053
[notification-pref]: https://github.com/mozilla-firefox/firefox/blob/a4659fd0471869d7cd890de346b90f9efad642bb/modules/libpref/init/StaticPrefList.yaml#L19904-L19912
