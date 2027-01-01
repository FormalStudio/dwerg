//! Where everything is in the overview. The sizes are GNOME's, measured (`docs/research/gnome/overview.md`), and the
//! tests hold them against `geometry.json`.

use crate::{Desktop, Output, OutputId, Rect, Size, WindowId, WorkspaceId};

/// What an output shows at rest. The numbers are the stops of the overview's progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The desktop.
    Desktop = 0,
    /// The overview with window previews.
    Windows = 1,
    /// The overview with the app grid.
    Apps = 2,
}

/// The room that previews have in a workspace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Picker {
    /// GNOME's, which reaches a little beyond the workspace's background, with icons over what is below them.
    Gnome,
    /// Inside the background, with what hangs from the previews.
    Inside {
        /// From the background's edges to the previews, and to what hangs from the lowest ones.
        edge: f64,
        /// How far something hangs out below a preview.
        hangs: f64,
        /// From there to the row below.
        apart: f64,
    },
}

/// Where things are on an output in one [`View`], in the output's own coordinates and not snapped to pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    /// The background of each workspace, with the first one first. Those beside the active one are outside of the
    /// output or reach into it, except over the app grid, where all are in the picture.
    pub workspaces: Vec<(WorkspaceId, Rect)>,
    /// Every window on those that is not minimized, the lowest of each workspace first. One in no list is there on the
    /// desktop only.
    pub windows: Vec<(WindowId, Rect)>,
    /// The room for the dash, which is centred in it. Empty on the desktop.
    pub dash: Rect,
    /// The search entry. Empty on the desktop and on an output that is not the primary one, and so is `grid`.
    pub search: Rect,
    /// The room for the app grid. It is there in [`View::Apps`]; in the other views it is below the output.
    pub grid: Rect,
    /// The workspaces in small under the search entry, when there are more than two.
    pub strip: Option<Strip>,
}

/// The workspaces in small. A window is in its thumbnail as the desktop is in the work area: see [`Rect::mapped`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Strip {
    /// All of it.
    pub rect: Rect,
    /// A thumbnail for each workspace.
    pub thumbnails: Vec<(WorkspaceId, Rect)>,
    /// The frame around the active one.
    pub frame: Rect,
}

/// Between workspaces that slide on the desktop.
const DESKTOP_GAP: f64 = 100.;
/// Between workspaces in the overview.
const GAP: f64 = 24.;
/// A workspace beside the active one.
const INACTIVE: f64 = 0.94;
/// One above or below it. All of it is between the active one and the dash, so it can be pressed and dropped on.
const INACTIVE_IN_COLUMN: f64 = 0.15;
/// What a workspace has at most on an output without the search entry.
const SECONDARY: f64 = 0.8;
/// The workspace over the app grid, of the work area's height.
const SMALL: f64 = 0.15;
/// From the work area to the search entry, and its size.
const SEARCH_TOP: f64 = 12.;
const SEARCH: Size = Size::new(370., 37.);
/// The entry's row without the space below it.
const SEARCH_ROW: f64 = 47.;
/// What GNOME keeps for the dash with its distance from the edge, however small its icons are.
const DASH: f64 = 112.;
/// Between a workspace's background and the room for its previews, above and below. The sides follow from the shape.
const PADDING: f64 = 12.;
/// Between two thumbnails, and around all of them.
const THUMBNAIL_GAP: f64 = 6.;
const STRIP_BELOW: f64 = 8.;
/// Between two previews in a row, and between GNOME's rows.
const PREVIEW_GAP: f64 = 32.;
const PREVIEW_MOST: f64 = 0.95;

impl Desktop {
    /// Where everything on an output is in a view, with the workspace that is active now and GNOME's room for previews.
    /// Answers for an output that is gone with nothing.
    pub fn placement(&self, output: OutputId, view: View) -> Placement {
        let active = self.active_workspace(output);
        active.map_or_else(Placement::default, |active| self.placement_at(output, view, active, Picker::Gnome))
    }

    /// The same as if `active` was the active workspace. A swipe between two workspaces is the way from one of these
    /// answers to the other, in which sticky windows stay where they are.
    ///
    /// The order of the previews does not depend on which window is in front, so using one does not mix them up.
    pub fn placement_at(&self, output: OutputId, view: View, active: WorkspaceId, picker: Picker) -> Placement {
        self.placement_along(output, view, active, picker, self.vertical(active))
    }

    /// The switch follows the layout of the workspace it starts on.
    pub fn vertical(&self, id: WorkspaceId) -> bool {
        self.layout(id).is_some_and(|layout| self.rules().tiling.vertical.contains(&layout.name()))
    }

    /// Keep the original axis while the newly activated workspace slides into place.
    pub fn placement_along(
        &self,
        output: OutputId,
        view: View,
        active: WorkspaceId,
        picker: Picker,
        vertical: bool,
    ) -> Placement {
        let Some(on) = self.output(output) else { return Placement::default() };
        let row: Vec<_> = self.workspaces(output).collect();
        let Some(index) = row.iter().position(|w| w.id == active) else { return Placement::default() };
        let primary = self.primary() == output;
        let screen = Rect { x: 0., y: 0., ..on.rect };
        let local = |r: Rect| Rect { x: r.x - on.rect.x, y: r.y - on.rect.y, ..r };
        let area = local(if view == View::Desktop { on.work_area() } else { on.beside_bar() });
        let dash = dash(screen, self.rules().dash);
        let mut placement = match view {
            View::Desktop => Placement::default(),
            _ if primary => controls(screen, area, view, dash),
            _ => Placement { dash: dash_room(area, dash), ..Placement::default() },
        };
        if primary && view != View::Desktop && row.len() > 2 {
            let ids: Vec<_> = row.iter().map(|w| w.id).collect();
            placement.strip = Some(strip(screen, area, view, &ids, index));
        }
        let grid = view == View::Apps && primary;
        let column = vertical && !grid;
        let room = match room(on, area, view, dash, primary.then_some(placement.strip.is_some()), column) {
            room if grid => {
                let gaps = (row.len() - 1) as f64 * GAP;
                let scale = ((area.width - 4. * GAP - gaps) / row.len() as f64 / room.width.max(1.)).clamp(0., 1.);
                room.centered(Size::new(room.width * scale, room.height * scale))
            }
            room => room,
        };

        let inactive = if column { INACTIVE_IN_COLUMN } else { INACTIVE };
        let down = room.height * (1. + inactive) / 2. + GAP;
        // One further away is out of the picture on a low output too, and not behind the dash.
        let middle = room.y + room.height / 2.;
        let out = middle.max(screen.height - middle) + room.height * inactive / 2.;
        let along = |beside: f64| {
            let least = if beside.abs() > 1. { out } else { 0. };
            beside.signum() * (beside.abs() * down).max(least)
        };

        for (i, workspace) in row.iter().enumerate() {
            let beside = i as f64 - index as f64;
            // A sticky window is on the workspace that is active now, and here on the one asked for.
            let stacked = self.stacked_among(|window| match self.stays(window.id) {
                true => i == index && row.iter().any(|w| w.id == window.workspace),
                false => window.workspace == workspace.id,
            });
            let shown = stacked.into_iter().filter(|id| self.is_shown(*id));
            let windows = shown.map(|id| (id, local(self.windows[&id].rect)));
            if view == View::Desktop {
                let (x, y) = if vertical {
                    (0., beside * (screen.height + DESKTOP_GAP))
                } else {
                    (beside * (screen.width + DESKTOP_GAP), 0.)
                };
                placement.workspaces.push((workspace.id, Rect { x, y, ..screen }));
                placement.windows.extend(windows.map(|(id, rect)| (id, Rect { x: rect.x + x, y: rect.y + y, ..rect })));
                continue;
            }
            // Over the app grid all workspaces are in the picture, whichever is active.
            let from_middle = if grid { i as f64 - (row.len() - 1) as f64 / 2. } else { beside };
            let slot = if column {
                Rect { y: room.y + along(beside), ..room }
            } else {
                Rect { x: room.x + from_middle * (room.width + GAP), ..room }
            };
            let scale = if i == index { 1. } else { inactive };
            let small = slot.centered(Size::new(slot.width * scale, slot.height * scale));
            let windows = windows.filter(|(id, _)| self.windows[id].standing.is_listed());
            if grid {
                placement.workspaces.push((workspace.id, small));
                placement.windows.extend(windows.map(|(id, rect)| (id, rect.mapped(area, small))));
                continue;
            }
            let side = PADDING * area.width / area.height.max(1.);
            let background = Rect::new(
                slot.x + side,
                slot.y + PADDING,
                (slot.width - 2. * side).max(0.),
                (slot.height - 2. * PADDING).max(0.),
            );
            placement.workspaces.push((workspace.id, background.mapped(slot, small)));
            let windows: Vec<_> = windows.collect();
            let (room, apart) = picker.room(slot, background);
            // A window is one preview with the dialogs that are attached to it.
            let wholes = windows.iter().filter(|(id, _)| self.whole_of(*id) == *id);
            let wholes: Vec<_> = wholes.filter_map(|(id, _)| Some((*id, local(self.extent(*id)?)))).collect();
            let previews = previews(&wholes, room, apart, screen.height);
            placement.windows.extend(windows.into_iter().filter_map(|(id, rect)| {
                let at = wholes.iter().position(|(whole, _)| *whole == self.whole_of(id))?;
                Some((id, rect.mapped(wholes[at].1, previews[at].1).mapped(slot, small)))
            }));
        }
        placement
    }
}

impl Picker {
    /// The room in a workspace, and what is between two rows in it.
    fn room(self, slot: Rect, background: Rect) -> (Rect, f64) {
        let Self::Inside { edge, hangs, apart } = self else { return (slot, PREVIEW_GAP) };
        let size = Size::new(background.width - 2. * edge, background.height - 2. * edge - hangs);
        let size = Size::new(size.width.max(0.), size.height.max(0.));
        (Rect::new(background.x + edge, background.y + edge, size.width, size.height), hangs + apart)
    }
}

/// The space between the rows of the overview.
fn spacing(screen: Rect) -> f64 {
    (screen.height * 0.02).floor()
}

fn dash(screen: Rect, largest: Option<u32>) -> f64 {
    DASH.min((screen.height * 0.16).floor()).max(crate::dash::room(screen.height, largest))
}

/// The room for the dash at the lower edge, which every output has.
fn dash_room(area: Rect, dash: f64) -> Rect {
    Rect::new(area.x, area.y + area.height - dash, area.width, dash - crate::dash::FREE)
}

fn small_height(area: Rect) -> f64 {
    (area.height * SMALL).floor()
}

fn below_search(screen: Rect, area: Rect) -> f64 {
    area.y + SEARCH_ROW + spacing(screen)
}

/// What the primary output has.
fn controls(screen: Rect, area: Rect, view: View, dash: f64) -> Placement {
    let bottom = area.y + area.height;
    let search = Rect::new(area.x, area.y + SEARCH_TOP, area.width, SEARCH.height);
    let top = below_search(screen, area) + STRIP_BELOW + small_height(area) + spacing(screen);
    let grid = Rect::new(area.x, top, area.width, (bottom - dash - spacing(screen) - top).max(0.));
    Placement {
        dash: dash_room(area, dash),
        search: search.centered(Size { width: SEARCH.width.min(area.width), ..SEARCH }),
        grid: if view == View::Apps { grid } else { Rect { y: screen.height, ..grid } },
        ..Placement::default()
    }
}

/// The room of the active workspace, which has the shape of the work area. The primary output says whether it has the
/// strip. In a column there is room for another one above and below.
fn room(output: &Output, area: Rect, view: View, dash: f64, strip: Option<bool>, column: bool) -> Rect {
    let screen = Rect { x: 0., y: 0., ..output.rect };
    let shape = area.width / area.height.max(1.);
    let within = |room: Rect| {
        let most = if column { (room.height - 2. * GAP) / (1. + 2. * INACTIVE_IN_COLUMN) } else { room.height };
        let height = most.max(0.).min(room.width / shape.max(f64::EPSILON));
        room.centered(Size::new(height * shape, height))
    };
    let Some(strip) = strip else {
        let free = (area.height - dash - 2. * spacing(screen)).max(0.);
        let above = Rect::new(area.x, area.y + spacing(screen), area.width, free);
        return within(above.centered(Size::new(area.width * SECONDARY, free)));
    };
    let wide = |y: f64, height: f64| Rect::new(area.x + 2. * GAP, y, (area.width - 4. * GAP).max(0.), height.max(0.));
    let top = below_search(screen, area);
    if view == View::Apps {
        return within(wide(top + STRIP_BELOW, small_height(area)));
    }
    let top = if strip { top + strip_height(area) + STRIP_BELOW } else { top };
    within(wide(top, area.y + area.height - dash - spacing(screen) - top))
}

fn strip_height(area: Rect) -> f64 {
    area.height * 0.05
}

/// The strip under the search entry. Over the app grid it is half as large, and on its way out.
fn strip(screen: Rect, area: Rect, view: View, workspaces: &[WorkspaceId], active: usize) -> Strip {
    let count = workspaces.len() as f64;
    let gaps = (count - 1.) * THUMBNAIL_GAP;
    let most = (area.width - 4. * GAP - 2. * THUMBNAIL_GAP - gaps) / count;
    let height = (strip_height(area) - 2. * THUMBNAIL_GAP).floor().max(0.);
    let width = (height * area.width / area.height.max(1.)).floor().min(most.floor()).max(0.);
    let height = height.min(width * area.height / area.width.max(1.) + 1.);
    let middle = Rect { y: below_search(screen, area), height: strip_height(area), ..area };
    let all = (count * area.width * 0.05 + gaps + 2. * THUMBNAIL_GAP).min(area.width - 4. * GAP);
    let rect = middle.centered(Size::new(all, middle.height));
    let row = middle.centered(Size::new(count * width + gaps, height));
    let to = match view {
        View::Apps => rect.centered(Size::new(rect.width / 2., rect.height / 2.)),
        _ => rect,
    };
    let thumbnail = |i: usize| Rect::new(row.x + i as f64 * (width + THUMBNAIL_GAP), row.y, width, height);
    let around = thumbnail(active).centered(Size::new(width + THUMBNAIL_GAP, height + THUMBNAIL_GAP));
    Strip {
        rect: to,
        thumbnails: workspaces.iter().enumerate().map(|(i, id)| (*id, thumbnail(i).mapped(rect, to))).collect(),
        frame: around.mapped(rect, to),
    }
}

/// A window in the picker, at the size it has when all are shown at their own.
struct Preview {
    id: WindowId,
    rect: Rect,
    /// Small windows are drawn larger than the others.
    share: f64,
}

impl Preview {
    fn width(&self) -> f64 {
        self.rect.width * self.share
    }

    fn height(&self) -> f64 {
        self.rect.height * self.share
    }
}

#[derive(Default)]
struct Row {
    windows: std::ops::Range<usize>,
    width: f64,
    height: f64,
    scale: f64,
}

impl Row {
    fn gaps(&self) -> f64 {
        self.windows.len().saturating_sub(1) as f64 * PREVIEW_GAP
    }
}

/// The windows of a workspace in rows, near to where they are on the desktop. Answers in the order it was asked in.
fn previews(windows: &[(WindowId, Rect)], room: Rect, apart: f64, screen_height: f64) -> Vec<(WindowId, Rect)> {
    let mut all: Vec<_> = windows
        .iter()
        .map(|(id, rect)| Preview {
            id: *id,
            rect: *rect,
            share: 1.5 - 0.5 * (rect.height / screen_height.max(1.)).min(1.),
        })
        .collect();
    let middle = |preview: &Preview| preview.rect.center();
    all.sort_by(|a, b| middle(a).y.total_cmp(&middle(b).y).then(a.id.cmp(&b.id)));

    let mut best: (f64, Vec<Row>) = (f64::MIN, Vec::new());
    for count in 1..=all.len() {
        let rows = rows(&all, room, apart, count);
        let score = score(&rows, room, apart);
        if score <= best.0 {
            break;
        }
        best = (score, rows);
    }
    let rows = best.1;

    let mut places: Vec<(WindowId, Rect)> = Vec::with_capacity(all.len());
    let mut y = room.y + (room.height - total_height(&rows, apart)) / 2.;
    let alone = rows.len() == 1;
    for row in &rows {
        let windows = &mut all[row.windows.clone()];
        windows.sort_by(|a, b| middle(a).x.total_cmp(&middle(b).x).then(a.id.cmp(&b.id)));
        let scale = |window: &Preview| (row.scale * window.share).min(PREVIEW_MOST);
        let width: f64 = windows.iter().map(|w| w.rect.width * scale(w)).sum::<f64>() + row.gaps();
        let height = row.height * row.scale;
        let mut x = room.x + (room.width - width) / 2.;
        for window in windows {
            let size = Size::new(window.rect.width * scale(window), window.rect.height * scale(window));
            let above = height - size.height;
            let top = y + if alone { above / 2. } else { above };
            places.push((window.id, Rect::new(x, top, size.width, size.height)));
            x += size.width + PREVIEW_GAP;
        }
        y += height + apart;
    }
    windows.iter().filter_map(|(id, _)| places.iter().find(|(other, _)| other == id).copied()).collect()
}

fn total_height(rows: &[Row], apart: f64) -> f64 {
    rows.iter().map(|row| row.height * row.scale).sum::<f64>() + rows.len().saturating_sub(1) as f64 * apart
}

/// Fills rows until each has about the same width, and scales them into the room.
fn rows(windows: &[Preview], room: Rect, apart: f64, count: usize) -> Vec<Row> {
    let ideal = windows.iter().map(Preview::width).sum::<f64>() / count as f64;
    let mut rows = Vec::with_capacity(count);
    let mut next = 0;
    for i in 0..count {
        let mut row = Row { windows: next..next, ..Row::default() };
        while let Some(window) = windows.get(next) {
            // A row is as high as the window that did not fit into it any more, if that is higher. This is what GNOME
            // measures, and the scale of all previews follows from it.
            row.height = row.height.max(window.height());
            let fits = (ideal - row.width - window.width()).abs() < (ideal - row.width).abs();
            if i + 1 < count && !row.windows.is_empty() && !fits {
                break;
            }
            row.width += window.width();
            next += 1;
            row.windows.end = next;
        }
        rows.push(row);
    }
    let height: f64 = rows.iter().map(|row| row.height).sum();
    let tall = (room.height - (count - 1) as f64 * apart).max(0.) / height.max(1.);
    for row in &mut rows {
        let wide = (room.width - row.gaps()).max(0.) / row.width.max(1.);
        row.scale = tall.min(wide).min(PREVIEW_MOST);
    }
    rows
}

/// Large previews count, and a tenth of that the space they use.
fn score(rows: &[Row], room: Rect, apart: f64) -> f64 {
    let scale = rows.iter().map(|row| row.scale).fold(PREVIEW_MOST, f64::min);
    let width = rows.iter().map(|row| row.width * scale + row.gaps()).fold(0., f64::max);
    let height = rows.iter().map(|row| row.height * scale).sum::<f64>() + (rows.len() - 1) as f64 * apart;
    scale + 0.1 * width * height / (room.width * room.height).max(1.)
}
