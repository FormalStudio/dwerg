//! All sources as one list, in which an app that several of them have is there once.

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    sync::Arc,
};

use crate::{App, AppId, Error, Kind, Listing, Offer, OfferId, OnMachine, Reach, SourceId, SourceInfo};

/// Everything that can be had. It does not change: there is a new one when something did.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    apps: Vec<Arc<App>>,
    by_id: HashMap<AppId, usize>,
    /// The sources that there are.
    pub sources: Vec<SourceInfo>,
    /// The ones that could not be read, by their names, and why.
    pub failed: Vec<(String, Error)>,
}

impl Catalog {
    /// Makes one of what the sources list and of what is on the machine.
    pub fn new(sources: Vec<SourceInfo>, listings: Vec<Listing>, machine: &[OnMachine]) -> Self {
        let names: HashMap<_, _> = sources.iter().map(|source| (&source.id, &source.name)).collect();
        let mut apps = merge(listings);
        mark(&mut apps, machine, |id| names.get(id).map_or_else(|| id.to_string(), |name| (*name).clone()));
        tell_apart(&mut apps, &sources);
        apps.sort_by_cached_key(|app| (app.name.to_lowercase(), app.id.clone()));
        let by_id = apps.iter().enumerate().map(|(at, app)| (app.id.clone(), at)).collect();
        Self { apps: apps.into_iter().map(Arc::new).collect(), by_id, sources, failed: Vec::new() }
    }

    /// Everything, by name.
    pub fn apps(&self) -> &[Arc<App>] {
        &self.apps
    }

    /// The entry of this id.
    pub fn get(&self, id: &AppId) -> Option<&Arc<App>> {
        self.by_id.get(id).map(|at| &self.apps[*at])
    }

    /// The entry that has this offer. Several can share a package: this is the first.
    pub fn with_offer(&self, id: &OfferId) -> Option<(&Arc<App>, &Offer)> {
        self.apps.iter().find_map(|app| Some((app, app.offers.iter().find(|offer| offer.id == *id)?)))
    }

    /// The entry that has this offer, or a Flatpak of the same remote in the other installation.
    pub(crate) fn with_same(&self, id: &OfferId) -> Option<(&Arc<App>, &Offer)> {
        self.with_offer(id).or_else(|| {
            self.apps.iter().find_map(|app| Some((app, app.offers.iter().find(|offer| offer.id.is_same(id))?)))
        })
    }

    /// The apps of one of the main categories of the menu specification.
    pub fn in_category<'a>(&'a self, category: &'a str) -> impl Iterator<Item = &'a Arc<App>> {
        let is_app = |app: &&Arc<App>| matches!(app.kind, Kind::Desktop | Kind::Console);
        self.apps.iter().filter(is_app).filter(move |app| app.categories.iter().any(|it| it == category))
    }

    /// What is on the machine.
    pub fn installed(&self) -> impl Iterator<Item = &Arc<App>> {
        self.apps.iter().filter(|app| app.installed().is_some())
    }

    /// What there is for some words, the best first. All of them have to be there.
    pub fn search(&self, query: &str) -> Vec<Arc<App>> {
        let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let whole = words.join(" ");
        let mut found: Vec<_> = self.apps.iter().filter_map(|app| Some((score(app, &whole, &words)?, app))).collect();
        // They are sorted by name already, and stay so where they are equally good.
        found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        found.into_iter().map(|(_, app)| app.clone()).collect()
    }
}

/// How well an entry answers.
fn score(app: &App, whole: &str, words: &[String]) -> Option<u32> {
    let name = app.name.to_lowercase();
    let id = app.id.0.to_lowercase();
    let summary = app.summary.to_lowercase();
    let mut least = u32::MAX;
    for word in words {
        let begins = |text: &str| text.split(|c: char| !c.is_alphanumeric()).any(|part| part.starts_with(&**word));
        let points = if name == *word {
            90
        } else if name.starts_with(&**word) {
            70
        } else if begins(&name) {
            60
        } else if app.offers.iter().any(|offer| offer.id.name().to_lowercase() == *word) {
            55
        } else if name.contains(&**word) {
            40
        } else if app.keywords.iter().any(|keyword| keyword.to_lowercase().starts_with(&**word)) {
            35
        } else if id.contains(&**word) {
            25
        } else if begins(&summary) {
            20
        } else {
            return None;
        };
        least = least.min(points);
    }
    if name == whole {
        least = 100;
    }
    let kind = match app.kind {
        Kind::Desktop => 12,
        Kind::Console => 8,
        Kind::Addon | Kind::Other => 2,
        Kind::Package => 0,
    };
    let votes = app.offers.iter().filter_map(|offer| offer.aur.as_ref()).map(|aur| aur.votes).max().unwrap_or(0);
    Some(least * 100 + kind * 100 + votes.min(99) + u32::from(app.installed().is_some()) * 50)
}

/// An id without what differs between sources that mean the same app.
fn key(id: &str) -> String {
    id.strip_suffix(".desktop").unwrap_or(id).to_lowercase()
}

/// The address of a project, without what is written in different ways.
fn place(app: &App) -> Option<String> {
    let url = &app.links.iter().find(|link| link.kind == "homepage")?.url;
    let url = url.split_once("://").map_or(&**url, |(_, rest)| rest);
    let url = url.strip_prefix("www.").unwrap_or(url).trim_end_matches('/').to_lowercase();
    (!url.is_empty()).then_some(url)
}

/// What a package is called without how it was built.
fn plain(package: &str) -> &str {
    let endings = ["-bin", "-git", "-appimage", "-stable", "-desktop"];
    endings.iter().find_map(|ending| package.strip_suffix(ending)).filter(|name| !name.is_empty()).unwrap_or(package)
}

/// The names under which a package of the same project may go.
fn names(app: &App) -> Vec<String> {
    let name = app.name.to_lowercase();
    let last = app.id.0.rsplit(['.', ':']).next().unwrap_or_default().to_lowercase();
    let packages = app.offers.iter().map(|offer| &offer.id);
    let packages = packages.filter(|id| !matches!(id.source, SourceId::Flatpak(_)));
    let packages = packages.map(|id| plain(id.name()).to_lowercase());
    [name.replace(' ', "-"), name.replace(' ', ""), last].into_iter().chain(packages).collect()
}

/// Makes one entry of all that are the same app. The first source says what it is, and the others what that one does not.
fn merge(listings: Vec<Listing>) -> Vec<App> {
    let mut apps: Vec<App> = Vec::with_capacity(listings.len());
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let (packages, components): (Vec<_>, Vec<_>) =
        listings.into_iter().partition(|listing| listing.app.kind == Kind::Package);
    // One can go by the names of two that nothing connected before, so all of them are looked at before any is an entry.
    let mut groups: Vec<usize> = (0..components.len()).collect();
    fn first(groups: &mut [usize], mut at: usize) -> usize {
        while groups[at] != at {
            groups[at] = groups[groups[at]];
            at = groups[at];
        }
        at
    }
    let mut named: HashMap<String, usize> = HashMap::new();
    for (at, Listing { app, aliases }) in components.iter().enumerate() {
        for id in aliases.iter().chain([&app.id.0]) {
            let other = *named.entry(key(id)).or_insert(at);
            let (one, other) = (first(&mut groups, at), first(&mut groups, other));
            // The one that was listed first stays the first of all of them.
            groups[one.max(other)] = one.min(other);
        }
    }
    let mut places = HashMap::new();
    for (at, Listing { app, .. }) in components.into_iter().enumerate() {
        match places.entry(first(&mut groups, at)) {
            Entry::Occupied(there) => join(&mut apps[*there.get()], app),
            Entry::Vacant(place) => {
                place.insert(apps.len());
                apps.push(app);
            }
        }
    }
    for (id, at) in named {
        by_key.insert(id, places[&first(&mut groups, at)]);
    }
    let mut by_place: HashMap<String, Vec<usize>> = HashMap::new();
    for (at, app) in apps.iter().enumerate() {
        by_place.entry(place(app).unwrap_or_default()).or_default().push(at);
    }
    by_place.remove("");
    for Listing { app, .. } in packages {
        let own = names(&app);
        let same = |at: &&usize| names(&apps[**at]).iter().any(|name| own.contains(name));
        let place = place(&app);
        let there = by_key.get(&key(&app.id.0)).copied();
        let there = there.or_else(|| by_place.get(place.as_ref()?)?.iter().find(same).copied());
        match there {
            Some(at) => join(&mut apps[at], app),
            None => {
                by_key.insert(key(&app.id.0), apps.len());
                if let Some(place) = place {
                    by_place.entry(place).or_default().push(apps.len());
                }
                apps.push(app);
            }
        }
    }
    apps
}

fn join(app: &mut App, other: App) {
    for offer in other.offers {
        if !app.offers.iter().any(|there| there.id == offer.id) {
            app.offers.push(offer);
        }
    }
    let fill = |mine: &mut String, theirs: String| {
        if mine.is_empty() {
            *mine = theirs;
        }
    };
    fill(&mut app.summary, other.summary);
    fn fill_list<T>(mine: &mut Vec<T>, theirs: Vec<T>) {
        if mine.is_empty() {
            *mine = theirs;
        }
    }
    fill_list(&mut app.description, other.description);
    fill_list(&mut app.screenshots, other.screenshots);
    fill_list(&mut app.categories, other.categories);
    fill_list(&mut app.keywords, other.keywords);
    fill_list(&mut app.links, other.links);
    fill_list(&mut app.releases, other.releases);
    app.icon = app.icon.take().or(other.icon);
    app.developer = app.developer.take().or(other.developer);
    app.license = app.license.take().or(other.license);
    app.age = app.age.or(other.age);
}

/// Says of each offer whether it is on the machine, and makes entries of what is there and nowhere listed.
fn mark(apps: &mut Vec<App>, machine: &[OnMachine], source_name: impl Fn(&SourceId) -> String) {
    let mut there: HashMap<&OfferId, (&OnMachine, bool)> = machine.iter().map(|it| (&it.id, (it, false))).collect();
    // The distribution's package manager has those of the AUR as well.
    for on in machine.iter().filter(|on| on.id.source == SourceId::Aur) {
        there.remove(&OfferId { source: SourceId::Distro, reference: on.id.reference.clone() });
    }
    for offer in apps.iter_mut().flat_map(|app| &mut app.offers) {
        offer.installed = there.get_mut(&offer.id).map(|(on, seen)| {
            *seen = true;
            if let Some(newer) = &on.newer {
                offer.version = Some(newer.clone());
            }
            on.installed.clone()
        });
    }
    let mut unlisted: Vec<_> = there.into_values().filter(|(_, seen)| !seen).map(|(on, _)| on).collect();
    unlisted.sort_by(|a, b| a.id.cmp(&b.id));
    // A copy from the other installation, or from a remote that has gone since, belongs to the entry of the same Flatpak.
    let mut flatpaks: HashMap<String, usize> = HashMap::new();
    for (at, app) in apps.iter().enumerate() {
        for offer in app.offers.iter().filter(|offer| matches!(offer.id.source, SourceId::Flatpak(_))) {
            flatpaks.entry(offer.id.reference.clone()).or_insert(at);
        }
    }
    unlisted.retain(|on| {
        let at = matches!(on.id.source, SourceId::Flatpak(_)).then(|| flatpaks.get(&on.id.reference)).flatten();
        if let Some(at) = at {
            apps[*at].offers.push(offer_of(on, source_name(&on.id.source)));
        }
        at.is_none()
    });
    apps.extend(unlisted.into_iter().map(|on| App {
        id: AppId(format!("package:{}", on.id.reference)),
        kind: on.kind,
        name: on.name.clone(),
        summary: on.summary.clone(),
        offers: vec![offer_of(on, source_name(&on.id.source))],
        ..App::default()
    }));
    for app in apps {
        app.offers.sort_by_key(|offer| (offer.installed.is_none(), offer.id.source.clone()));
    }
}

/// Says of which installation an offer is, where its source has a namesake in the other one.
fn tell_apart(apps: &mut [App], sources: &[SourceInfo]) {
    let is_flatpak = |id: &SourceId| matches!(id, SourceId::Flatpak(_));
    let named = |reach: Reach| {
        let of_reach = sources.iter().filter(move |it| is_flatpak(&it.id) && it.id.reach() == reach);
        of_reach.map(|it| &*it.name).collect::<HashSet<_>>()
    };
    let (own, all) = (named(Reach::User), named(Reach::Machine));
    for offer in apps.iter_mut().flat_map(|app| &mut app.offers) {
        let is_twice = own.contains(&*offer.source_name) && all.contains(&*offer.source_name);
        offer.installation = (is_twice && is_flatpak(&offer.id.source)).then(|| offer.id.source.reach());
    }
}

fn offer_of(on: &OnMachine, source_name: String) -> Offer {
    Offer {
        id: on.id.clone(),
        source_name,
        installation: None,
        repository: None,
        version: on.newer.clone().or(on.installed.version.clone()),
        download_size: None,
        installed_size: None,
        installed: Some(on.installed.clone()),
        aur: None,
        verified: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Installed;
    use crate::RemoteId;

    fn flatpak(remote: &str, reach: Reach, branch: &str) -> OfferId {
        let source = SourceId::Flatpak(RemoteId::new(remote, reach));
        OfferId { source, reference: format!("app/org.a.B/x86_64/{branch}") }
    }

    fn listed(id: &str, aliases: &[&str], offer: OfferId) -> Listing {
        let on = OnMachine {
            id: offer,
            installed: Installed::default(),
            newer: None,
            name: String::new(),
            summary: String::new(),
            kind: Kind::Desktop,
        };
        let offers = vec![Offer { installed: None, ..offer_of(&on, String::new()) }];
        let app = App { id: AppId(id.into()), name: id.into(), kind: Kind::Desktop, offers, ..App::default() };
        Listing { app, aliases: aliases.iter().map(|&it| it.to_owned()).collect() }
    }

    #[test]
    fn one_that_goes_by_the_names_of_two_makes_all_three_one() {
        let of = |package: &str| OfferId { source: SourceId::Distro, reference: package.into() };
        let all = [
            listed("one", &[], of("a")),
            listed("two", &[], of("b")),
            listed("three", &["two", "one.desktop"], of("c")),
        ];
        let catalog = Catalog::new(Vec::new(), all.to_vec(), &[]);
        let names: Vec<_> = catalog.apps().iter().map(|app| (&*app.name, app.offers.len())).collect();
        assert_eq!(names, [("one", 3)]);
    }

    #[test]
    fn copies_of_both_installations_and_all_branches_are_offers_of_their_own() {
        let stable = || flatpak("flathub", Reach::User, "stable");
        let all =
            vec![listed("org.a.B", &[], stable()), listed("org.a.B", &[], flatpak("flathub", Reach::User, "beta"))];
        let on = |id: OfferId, commit: &str| OnMachine {
            installed: Installed { commit: Some(commit.into()), ..Installed::default() },
            id,
            newer: None,
            name: "B".into(),
            summary: String::new(),
            kind: Kind::Desktop,
        };
        let system = flatpak("flathub", Reach::Machine, "stable");
        let catalog = Catalog::new(Vec::new(), all, &[on(stable(), "1"), on(system.clone(), "2")]);
        assert_eq!(catalog.apps().len(), 1);
        let offers = &catalog.apps()[0].offers;
        let commits: Vec<_> =
            offers.iter().map(|it| it.installed.as_ref().and_then(|it| it.commit.as_deref())).collect();
        assert_eq!((commits, offers.len()), (vec![Some("1"), Some("2"), None], 3));
        assert_eq!(offers[1].id, system);
    }
}
