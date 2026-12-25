//! Where a window opens.

use crate::{Command, Desktop, NewWindow, OutputId, Point, Rect, Size, Window, WindowState, WorkspaceId};

/// A window with more than this share of the work area opens maximized, and has at most the root of it of each side when it
/// is that no longer.
const FILLS: f64 = 0.8;
/// How far a window lies from one that has its place already, and how near that one has to be.
const STEP: f64 = 50.;
const NEAR: f64 = 15.;

impl Desktop {
    pub(crate) fn add_window(&mut self, new: NewWindow) {
        if self.windows.contains_key(&new.id) {
            return;
        }
        let parent = new.parent.and_then(|parent| self.windows.get(&parent));
        let wanted = wanted(&new);
        let screen = &self.screens[&self.opens_on(&new)];
        let workspace = parent.map_or(screen.active, |parent| parent.workspace);
        let area = screen.output.work_area();
        // Fullscreen and in a layout it has the size it was given, which says nothing of its own.
        let own = !new.state.fullscreen && self.is_free(workspace);
        let fills = own && wanted.is_none() && parent.is_none() && fills(&new, area);
        let rect = wanted.unwrap_or_else(|| {
            let over = parent.map_or(area, |parent| parent.rect);
            let most = if fills { FILLS.sqrt() } else { f64::INFINITY };
            let size = Size::new(new.size.width.min(area.width * most), new.size.height.min(area.height * most));
            // The app is told this one, so it is in whole pixels, and as many are left on both sides.
            let whole = |size: f64, area: f64| area - 2. * ((area - size) / 2.).ceil();
            let even = || Size::new(whole(size.width, area.width), whole(size.height, area.height));
            let size = if fills { even() } else { size };
            let rect = over.centered(size);
            let rect = Rect { x: rect.x.round(), y: rect.y.round(), ..rect };
            match parent {
                None => self.beside_others(rect, workspace, area),
                // A column that is not whole in the picture comes with its dialog.
                Some(_) if over.moved_into(area) == over => rect.moved_into(area),
                Some(_) => rect,
            }
        });
        let parent = parent.map(|parent| parent.id);
        let window = Window {
            id: new.id,
            workspace,
            parent,
            state: WindowState { maximized: new.state.maximized || fills, ..new.state },
            rect,
            restore: None,
            given: None,
            over: None,
            min_size: new.min_size,
            max_size: new.max_size,
            listed: new.listed,
            floats: new.floats,
            loose: is_loose(&new) || parent.is_some(),
            opened: self.opened,
        };
        self.opened += 1;
        self.windows.insert(new.id, window);
        let focus = new.focus && new.listed && self.is_visible(new.id);
        self.insert_raised(new.id, focus || !new.listed);
        if new.listed {
            // The next one to switch to, after the one in use, also where only that one's workspace is looked at.
            let last =
                self.history.iter().rposition(|id| self.windows[id].workspace == workspace && self.is_shown(*id));
            self.history.insert(last.unwrap_or(self.history.len().saturating_sub(1)), new.id);
        }
        if focus {
            self.activate(new.id);
        }
    }

    fn opens_on(&self, new: &NewWindow) -> OutputId {
        let parent = new.parent.and_then(|parent| self.windows.get(&parent));
        parent
            .map(|parent| self.output_of(parent.workspace))
            .or(new.output.filter(|id| self.screens.contains_key(id)))
            .or(wanted(new).and_then(|rect| self.output_at(rect)))
            .unwrap_or(self.current)
    }

    /// The place, or the next one down and to the right where no window has its corner. At the lower or right edge it goes on
    /// from the area's own corner, one step further to the right each time.
    fn beside_others(&self, place: Rect, workspace: WorkspaceId, area: Rect) -> Rect {
        let mut taken: Vec<Point> = self
            .windows
            .values()
            .filter(|window| window.workspace == workspace && window.listed && self.is_shown(window.id))
            .map(|window| Point::new(window.rect.x, window.rect.y))
            .collect();
        let near = |at: Rect, other: &Point| (at.x - other.x).abs() < NEAR && (at.y - other.y).abs() < NEAR;
        let (mut at, mut rows) = (place, 0.);
        // Each step uses up one of them, so it ends.
        while let Some(i) = taken.iter().position(|other| near(at, other)) {
            taken.swap_remove(i);
            (at.x, at.y) = (at.x + STEP, at.y + STEP);
            if at.moved_into(area) != at {
                (at.x, at.y) = (area.x + rows * STEP, area.y);
                rows += 1.;
            }
        }
        at.moved_into(area)
    }

    /// How it would be after this.
    pub fn imagine(&self, command: Command) -> Self {
        let mut desktop = Self { imagined: true, ..self.clone() };
        desktop.apply(command);
        desktop
    }

    /// The size a window would be given if it opened now, or none when it may choose its own.
    pub fn first_size(&self, new: &NewWindow) -> Option<Size> {
        let desktop = self.imagine(Command::AddWindow(new.clone()));
        desktop.windows.get(&new.id).filter(|window| window.restore.is_some()).map(|window| window.rect.size())
    }
}

/// Where a new window asked to be.
fn wanted(new: &NewWindow) -> Option<Rect> {
    new.place.map(|at| Rect::new(at.x, at.y, new.size.width, new.size.height))
}

/// Whether a new window floats by what it is: it cannot take another size, or it knows where it belongs.
fn is_loose(new: &NewWindow) -> bool {
    let one_size = new.max_size.is_some_and(|max| max.width <= new.min_size.width || max.height <= new.min_size.height);
    one_size || new.place.is_some() || !new.listed
}

/// Whether a new window is as good as maximized.
fn fills(new: &NewWindow, area: Rect) -> bool {
    let grows = new.max_size.is_none_or(|max| max.width >= area.width && max.height >= area.height);
    grows && new.size.width * new.size.height > FILLS * area.width * area.height
}
