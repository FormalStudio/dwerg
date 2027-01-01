//! What of a frame can go on a plane of its own, and why the rest was drawn. Smithay's `DrmCompositor` tries the planes. This
//! says what it is to try: the pointer, and one small picture with everything that is over a fullscreen window.

use std::{collections::BTreeSet, ops::Range, os::fd::OwnedFd};

use dwerg_comp::backend::Way;
use dwerg_render::{Element, Frame, NodeId, Paint, Renderer};
use smithay::{
    backend::{
        allocator::{
            Allocator as _, Buffer as _, Format, Fourcc, Modifier,
            dmabuf::{AsDmabuf as _, Dmabuf},
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{DrmDeviceFd, PlaneInfo},
        renderer::{
            element::{
                Element as Shape, Id, Kind, RenderElement, RenderElementPresentationState, RenderElementStates,
                UnderlyingStorage,
            },
            gles::{GlesError, GlesFrame, GlesRenderer},
            sync::SyncPoint,
            utils::{CommitCounter, DamageSet, OpaqueRegions},
        },
    },
    utils::{Buffer, Physical, Rectangle, Scale, Size, Transform, user_data::UserDataMap},
    wayland::dmabuf::get_dmabuf,
};

/// Sides of a sheet are multiples of this, so that something that grows does not need a new one for each frame.
const STEP: u32 = 64;

/// The pictures there can be: one on the screen, one on its way there, and one that is drawn.
const SHEETS: usize = 3;

/// One thing for the display to show.
pub enum Piece {
    /// It is drawn, or shown as it is when it covers all.
    Plain(Element),
    /// The pointer, for the cursor plane, with an identity that stays when it only moves.
    Pointer(Element, Id, CommitCounter),
    /// What is drawn on a plate already. The elements are there for the case that no plane takes it.
    Plate(Shown, Vec<Element>),
}

impl Piece {
    pub fn node(&self) -> Option<NodeId> {
        match self {
            Self::Plain(element) | Self::Pointer(element, ..) => Some(element.node()),
            Self::Plate(_, elements) => elements.first().map(Element::node),
        }
    }

    /// Whether it is the pointer on its own plane.
    fn is_pointer(&self) -> bool {
        matches!(self, Self::Pointer(..))
    }

    fn element(&self) -> Option<&Element> {
        match self {
            Self::Plain(element) | Self::Pointer(element, ..) => Some(element),
            Self::Plate(..) => None,
        }
    }
}

impl Shape for Piece {
    fn id(&self) -> &Id {
        match self {
            Self::Plain(element) => element.id(),
            Self::Pointer(_, id, _) => id,
            Self::Plate(shown, _) => &shown.id,
        }
    }

    fn current_commit(&self) -> CommitCounter {
        match self {
            Self::Plain(element) => element.current_commit(),
            Self::Pointer(_, _, commit) => *commit,
            Self::Plate(shown, _) => shown.commit,
        }
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        match self {
            Self::Plain(element) | Self::Pointer(element, ..) => element.src(),
            Self::Plate(shown, _) => {
                Rectangle::from_size((f64::from(shown.place.size.w), f64::from(shown.place.size.h)).into())
            }
        }
    }

    fn transform(&self) -> Transform {
        self.element().map_or(Transform::Normal, Shape::transform)
    }

    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        match self {
            Self::Plain(element) | Self::Pointer(element, ..) => element.geometry(scale),
            Self::Plate(shown, _) => shown.place,
        }
    }

    fn damage_since(&self, scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        match self {
            Self::Plain(element) => element.damage_since(scale, commit),
            _ if commit == Some(self.current_commit()) => DamageSet::default(),
            _ => DamageSet::from_slice(&[Rectangle::from_size(self.geometry(scale).size)]),
        }
    }

    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        self.element().map(|element| element.opaque_regions(scale)).unwrap_or_default()
    }

    fn alpha(&self) -> f32 {
        self.element().map_or(1., Shape::alpha)
    }

    fn kind(&self) -> Kind {
        match self {
            Self::Plain(_) => Kind::Unspecified,
            Self::Pointer(..) => Kind::Cursor,
            Self::Plate(..) => Kind::ScanoutCandidate,
        }
    }

    fn is_framebuffer_effect(&self) -> bool {
        self.element().is_some_and(Shape::is_framebuffer_effect)
    }

    fn framebuffer_capture_region(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.element().map_or_else(|| self.geometry(scale), |element| element.framebuffer_capture_region(scale))
    }
}

impl RenderElement<GlesRenderer> for Piece {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque: &[Rectangle<i32, Physical>],
        cache: Option<&UserDataMap>,
    ) -> Result<(), GlesError> {
        match self {
            Self::Plain(element) | Self::Pointer(element, ..) => element.draw(frame, src, dst, damage, opaque, cache),
            Self::Plate(shown, elements) => {
                let damage: Vec<_> = damage.iter().map(|r| Rectangle::new(r.loc + dst.loc, r.size)).collect();
                elements.iter().rev().try_for_each(|element| {
                    let mut to = element.geometry(1.0.into());
                    to.loc += dst.loc - shown.place.loc;
                    element.draw_within(frame, to, &damage)
                })
            }
        }
    }

    fn capture_framebuffer(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        cache: &UserDataMap,
    ) -> Result<(), GlesError> {
        self.element().map_or(Ok(()), |element| element.capture_framebuffer(frame, src, dst, cache))
    }

    fn underlying_storage(&self, renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        match self {
            Self::Plain(element) | Self::Pointer(element, ..) => element.underlying_storage(renderer),
            Self::Plate(shown, _) => Some(UnderlyingStorage::Dmabuf(&shown.sheet)),
        }
    }
}

/// A picture that is finished, and where it goes.
#[derive(Clone)]
pub struct Shown {
    sheet: Dmabuf,
    place: Rectangle<i32, Physical>,
    id: Id,
    commit: CommitCounter,
    /// What is on it.
    of: Of,
}

/// Tells what is on a sheet from something else.
#[derive(Clone, Debug, PartialEq)]
pub enum Of {
    /// The pointer, and which version of its picture. It looks the same wherever it is.
    Pointer(Paint, Option<CommitCounter>, Size<i32, Physical>),
    /// Each thing, and where it is on the sheet.
    Things(Vec<(Id, CommitCounter, Rectangle<i32, Physical>)>),
}

impl Of {
    pub fn things(elements: &[Element], place: Rectangle<i32, Physical>) -> Self {
        let thing = |element: &Element| {
            let mut own = element.geometry(1.0.into());
            own.loc -= place.loc;
            (element.id().clone(), element.current_commit(), own)
        };
        Self::Things(elements.iter().map(thing).collect())
    }
}

impl Of {
    fn pointer(renderer: &Renderer, paint: Paint, size: Size<i32, Physical>) -> Self {
        let version = match paint {
            Paint::Picture { id, .. } => renderer.version(id),
            _ => None,
        };
        Self::Pointer(paint, version, size)
    }
}

/// Tells the cursor plane when the pointer looks different, and not only when it is elsewhere.
pub struct Look {
    of: Option<Of>,
    id: Id,
    commit: CommitCounter,
}

impl Default for Look {
    fn default() -> Self {
        Self { of: None, id: Id::new(), commit: CommitCounter::default() }
    }
}

impl Look {
    pub fn piece(&mut self, element: Element, of: Of) -> Piece {
        if self.of.as_ref() != Some(&of) {
            self.of = Some(of);
            self.commit.increment();
        }
        Piece::Pointer(element, self.id.clone(), self.commit)
    }
}

/// Small pictures of our own for one overlay plane. One is shown only when the GPU is done with it, so a window that is
/// scanned out never waits for what is over it, however busy its game keeps the GPU.
pub struct Plate {
    allocator: GbmAllocator<DrmDeviceFd>,
    formats: Vec<(Fourcc, Vec<Modifier>)>,
    sheets: Vec<Dmabuf>,
    id: Id,
    commit: CommitCounter,
    ready: Option<Shown>,
    drawing: Option<(Shown, SyncPoint)>,
}

/// What a plate has to say of something that is over a window.
pub enum Offer {
    /// This is on it, which can be a little older than what was asked for.
    Ready(Shown),
    /// The first picture of it is still drawn.
    Soon,
    /// There can be none, so it is drawn with the rest.
    No,
}

impl Plate {
    /// None when no plane can show what this GPU draws with an alpha channel.
    pub fn new(gbm: &GbmDevice<DrmDeviceFd>, planes: &[PlaneInfo], drawn: &[Format]) -> Option<Self> {
        let modifiers = |code: Fourcc| {
            let on_planes = planes.iter().flat_map(|plane| plane.formats.iter());
            let mut both: Vec<_> =
                on_planes.filter(|f| f.code == code && drawn.contains(f)).map(|f| f.modifier).collect();
            both.dedup();
            (code, both)
        };
        let formats: Vec<_> = [Fourcc::Argb8888, Fourcc::Abgr8888].map(modifiers).into_iter().collect();
        let formats: Vec<_> = formats.into_iter().filter(|(_, modifiers)| !modifiers.is_empty()).collect();
        let allocator = GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
        let (id, commit) = (Id::new(), CommitCounter::default());
        (!formats.is_empty()).then_some(Self {
            allocator,
            formats,
            sheets: Vec::new(),
            id,
            commit,
            ready: None,
            drawing: None,
        })
    }

    /// Nothing is over the window any more.
    pub fn clear(&mut self) {
        self.sheets.clear();
        (self.ready, self.drawing) = (None, None);
    }

    /// The GPU may be done.
    pub fn settle(&mut self) {
        if let Some((shown, _)) = self.drawing.take_if(|(_, point)| point.is_reached()) {
            self.ready = Some(shown);
        }
    }

    /// Puts something on it, unless it is there. With it comes a fence, when there is one to wait for: the output is to be
    /// drawn again after it.
    pub fn show(
        &mut self,
        renderer: &mut Renderer,
        elements: &[Element],
        place: Rectangle<i32, Physical>,
        of: Of,
    ) -> (Offer, Option<OwnedFd>) {
        self.settle();
        let mut fence = None;
        let is_drawn = self.ready.as_ref().is_some_and(|shown| shown.of == of && shown.place.size == place.size);
        // One at a time: what comes after it is drawn when it is done.
        if !is_drawn && self.drawing.is_none() {
            match self.draw(renderer, elements, place, of.clone()) {
                Ok(new) => fence = new,
                Err(error) => {
                    tracing::warn!(error, "no picture for the overlay plane");
                    return (Offer::No, None);
                }
            }
            self.settle();
        }
        match &mut self.ready {
            Some(shown) => {
                if shown.of == of && shown.place.size == place.size {
                    shown.place.loc = place.loc;
                }
                (Offer::Ready(shown.clone()), fence)
            }
            None => (Offer::Soon, fence),
        }
    }

    fn draw(
        &mut self,
        renderer: &mut Renderer,
        elements: &[Element],
        place: Rectangle<i32, Physical>,
        of: Of,
    ) -> Result<Option<OwnedFd>, String> {
        let Some(mut sheet) = self.sheet(place.size)? else { return Ok(None) };
        let point = renderer.paint(&mut sheet, elements, place.loc).map_err(|error| error.to_string())?;
        self.commit.increment();
        let shown = Shown { sheet, place, id: self.id.clone(), commit: self.commit, of };
        let fence = point.export();
        if fence.is_none() {
            // Nothing would say when it is done.
            point.wait().map_err(|_| "the wait for the GPU was interrupted")?;
            self.ready = Some(shown);
        } else {
            self.drawing = Some((shown, point));
        }
        Ok(fence)
    }

    /// One that is neither on the screen nor on its way there, or none when all are.
    fn sheet(&mut self, size: Size<i32, Physical>) -> Result<Option<Dmabuf>, String> {
        let whole = |side: i32| side.max(1).cast_unsigned().next_multiple_of(STEP);
        let size = (whole(size.w), whole(size.h));
        self.sheets.retain(|sheet| (sheet.width(), sheet.height()) == size);
        if let Some(free) = self.sheets.iter().find(|sheet| !sheet.is_shared()) {
            return Ok(Some(free.clone()));
        }
        if self.sheets.len() == SHEETS {
            return Ok(None);
        }
        let mut refused = String::new();
        for (code, modifiers) in &self.formats {
            let new = self.allocator.create_buffer(size.0, size.1, *code, modifiers);
            match new.map_err(|error| error.to_string()).and_then(|new| new.export().map_err(|e| e.to_string())) {
                Ok(sheet) => {
                    self.sheets.push(sheet.clone());
                    return Ok(Some(sheet));
                }
                Err(error) => refused = error,
            }
        }
        Err(refused)
    }
}

/// The part of the output a plate can cover, as one of so many. What is larger is no overlay.
const LARGEST: i32 = 2;

/// What decides whether a plane takes a buffer: its format and size, or none for ordinary memory.
type Fit = Option<(Format, Size<i32, Buffer>)>;

/// The planes of one display, and what was found out about them.
pub struct Planes {
    look: Look,
    has_cursor: bool,
    /// For the pointer, where there is an overlay plane and none for cursors.
    pointer: Option<Plate>,
    /// For what is over a fullscreen window.
    over: Option<Plate>,
    /// No plane took the plate. It is not tried again before there is nothing over the window.
    refused: bool,
    /// The window whose own buffer no plane took. A plate would be of no use to it.
    stuck: Option<(NodeId, Fit)>,
}

/// A frame, ready for the display's compositor.
pub struct Arranged {
    /// The one in front first.
    pub pieces: Vec<Piece>,
    /// Whether that is the pointer.
    pointed: bool,
    /// Which of them are the fullscreen window, if there is one.
    window: Option<Range<usize>>,
    /// After each of these the output is to be drawn again.
    pub fences: Vec<OwnedFd>,
}

impl Planes {
    pub fn new(gbm: &GbmDevice<DrmDeviceFd>, planes: &smithay::backend::drm::Planes, drawn: &[Format]) -> Self {
        let has_cursor = !planes.cursor.is_empty();
        let plate = || Plate::new(gbm, &planes.overlay, drawn);
        Self {
            look: Look::default(),
            has_cursor,
            pointer: if has_cursor { None } else { plate() },
            over: plate(),
            refused: false,
            stuck: None,
        }
    }

    /// Makes the pieces of a frame.
    pub fn arrange(
        &mut self,
        renderer: &mut Renderer,
        frame: &Frame,
        white: Option<f32>,
    ) -> Result<Arranged, dwerg_render::Error> {
        if let Some(nits) = white {
            let pieces = plain(renderer.pq_elements(frame, nits)?);
            return Ok(Arranged { pieces, pointed: false, window: None, fences: Vec::new() });
        }
        let pointer = frame.quads.first().filter(|quad| Some(quad.node) == frame.cursor);
        let window = frame.fullscreen.as_ref().map(|window| window.quads.clone()).unwrap_or_default();
        let has_over = window.start > usize::from(pointer.is_some());
        if !has_over {
            self.refused = false;
            self.over.iter_mut().for_each(Plate::clear);
        }
        let takes_plate = has_over && !self.refused && self.stuck.is_none() && self.over.is_some();
        let flat = takes_plate.then(|| without_blur(frame, window.start));
        let mut elements = renderer.elements(flat.as_ref().unwrap_or(frame))?;
        elements.retain(|element| !element.is_blank());

        let (mut pieces, mut fences) = (Vec::with_capacity(elements.len()), Vec::new());
        if let Some(quad) = pointer.filter(|quad| elements.first().is_some_and(|first| first.node() == quad.node)) {
            let element = elements.remove(0);
            let (piece, fence) = self.pointer(renderer, element, quad.paint);
            pieces.push(piece);
            fences.extend(fence);
        }
        let pointed = !pieces.is_empty();
        let own: BTreeSet<_> = frame.quads.get(window).into_iter().flatten().map(|quad| quad.node).collect();
        let is_own = |element: &Element| own.contains(&element.node());
        let behind = elements.split_off(elements.iter().position(is_own).unwrap_or_default());
        let (over, fence) =
            if takes_plate { self.plate(renderer, elements, frame.size) } else { (plain(elements), None) };
        pieces.extend(over);
        fences.extend(fence);
        let first = pieces.len();
        let window = behind.iter().rposition(is_own).map(|last| first..first + last + 1);
        pieces.extend(plain(behind));
        if let Some(own) = window.as_ref().and_then(|window| pieces.get(window.start))
            && self.stuck != own.node().map(|node| (node, fit(own, renderer)))
        {
            self.stuck = None;
        }
        Ok(Arranged { pieces, pointed, window, fences })
    }

    fn pointer(&mut self, renderer: &mut Renderer, element: Element, paint: Paint) -> (Piece, Option<OwnedFd>) {
        let place = element.geometry(1.0.into());
        let of = Of::pointer(renderer, paint, place.size);
        if self.has_cursor {
            return (self.look.piece(element, of), None);
        }
        let Some(plate) = &mut self.pointer else { return (Piece::Plain(element), None) };
        let (offer, fence) = plate.show(renderer, std::slice::from_ref(&element), place, of);
        let piece = match offer {
            Offer::Ready(shown) => Piece::Plate(shown, vec![element]),
            Offer::Soon | Offer::No => Piece::Plain(element),
        };
        (piece, fence)
    }

    /// Everything over a fullscreen window as one piece. It is not there at all while its first picture is drawn.
    fn plate(
        &mut self,
        renderer: &mut Renderer,
        over: Vec<Element>,
        output: (i32, i32),
    ) -> (Vec<Piece>, Option<OwnedFd>) {
        let all = over.iter().map(|element| element.geometry(1.0.into())).reduce(Rectangle::merge);
        let place = all.and_then(|all| all.intersection(Rectangle::from_size(output.into())));
        let small = place.filter(|place| place.size.w * place.size.h <= output.0 * output.1 / LARGEST);
        let Some((place, plate)) = small.zip(self.over.as_mut()) else { return (plain(over), None) };
        match plate.show(renderer, &over, place, Of::things(&over, place)) {
            (Offer::Ready(shown), fence) => (vec![Piece::Plate(shown, over)], fence),
            (Offer::Soon, fence) => (Vec::new(), fence),
            (Offer::No, _) => (plain(over), None),
        }
    }

    /// Notes what the planes took, and says how the frame came to the screen. `scanned_out` is the piece that is shown in
    /// place of the display's own buffer. When the kernel was not `asked`, the planes had no chance to take something new,
    /// which is no refusal.
    pub fn judge(
        &mut self,
        renderer: &mut Renderer,
        size: (i32, i32),
        arranged: &Arranged,
        scanned_out: Option<NodeId>,
        states: &RenderElementStates,
        asked: bool,
    ) -> Way {
        let Arranged { pieces, window, .. } = arranged;
        let Some(window) = window.clone() else {
            return if scanned_out.is_some() { Way::Scanout } else { Way::Drawn };
        };
        let is_drawn = |piece: &&Piece| {
            let state = states.element_render_state(piece.id().clone()).map(|state| state.presentation_state);
            matches!(state, Some(RenderElementPresentationState::Rendering { .. }))
        };
        let (front, own) = (&pieces[..window.start], &pieces[window]);
        let is_shown = |node: NodeId| own.iter().any(|piece| piece.node() == Some(node));
        if !asked && (front.iter().any(|piece| is_drawn(&piece)) || !scanned_out.is_some_and(is_shown)) {
            return Way::Busy;
        }
        if let Some(over) = front.iter().find(is_drawn) {
            self.refused |= matches!(over, Piece::Plate(Shown { of: Of::Things(_), .. }, _));
            return over.node().map_or(Way::Several, Way::Over);
        }
        if let Some(node) = scanned_out {
            if !is_shown(node) {
                return Way::Over(node);
            }
            self.stuck = None;
            return Way::Scanout;
        }
        let Some(first) = own.first() else { return Way::Several };
        if own.iter().filter(is_drawn).count() > 1 {
            return Way::Several;
        }
        let place = first.geometry(1.0.into());
        if place != Rectangle::from_size(size.into()) {
            return Way::Place;
        }
        self.stuck = first.node().map(|node| (node, fit(first, renderer)));
        let source = first.transform().transform_size(first.src().size);
        if (source.w, source.h) == (f64::from(size.0), f64::from(size.1)) { Way::Buffer } else { Way::Size }
    }
}

// Smithay stops at the first opaque fullscreen element. Buffers behind it
// cannot reach the primary plane, even if a cursor is visible.
fn visible_xrgb(candidates: impl Iterator<Item = (Option<Fourcc>, bool)>) -> bool {
    for (format, covers_output) in candidates {
        if format.is_some_and(super::work::needs_alpha) {
            return true;
        }
        if covers_output {
            break;
        }
    }
    false
}

impl Arranged {
    /// Only pointers and plates are offered to overlay planes. Look for an XRGB client
    /// behind one of them, leaving a fullscreen client with nothing over it alone.
    pub fn xrgb_under_overlay(&self, renderer: &mut Renderer, size: (i32, i32)) -> bool {
        let mut pieces = self.pieces.iter();
        if !pieces.any(|piece| matches!(piece, Piece::Plate(..) | Piece::Pointer(..))) {
            return false;
        }
        let output = Rectangle::from_size(size.into());
        visible_xrgb(pieces.map(|piece| {
            let geometry = piece.geometry(1.0.into());
            let covers = geometry.contains_rect(output) && {
                let local = Rectangle::new(output.loc - geometry.loc, output.size);
                let opaque = piece.opaque_regions(1.0.into());
                opaque.iter().any(|region| region.contains_rect(local))
                    || (opaque.len() > 1
                        && Rectangle::subtract_rects_many_in_place(vec![local], opaque.iter().copied()).is_empty())
            };
            (fit(piece, renderer).map(|(format, _)| format.code), covers)
        }))
    }

    /// What became of the pointer, for the report.
    pub fn pointer(&self, states: &RenderElementStates) -> Option<String> {
        let piece = self.pieces.first().filter(|_| self.pointed)?;
        match states.element_render_state(piece.id().clone())?.presentation_state {
            RenderElementPresentationState::ZeroCopy => Some("Plane".into()),
            RenderElementPresentationState::Rendering { reason: Some(reason) } => Some(format!("{reason:?}")),
            RenderElementPresentationState::Rendering { reason: None } => Some("Drawn".into()),
            RenderElementPresentationState::Skipped => None,
        }
    }

    /// Which picture of a fullscreen window this is, when nothing but the pointer is over it.
    pub fn picture(&self) -> Option<(Id, CommitCounter)> {
        let own = self.window.clone()?;
        let picture = self.pieces.get(own.start)?;
        let alone = self.pieces[..own.start].iter().all(Piece::is_pointer);
        alone.then(|| (picture.id().clone(), picture.current_commit()))
    }

    /// The same of all its parts, whatever is over it.
    pub fn pictures(&self) -> Vec<(Id, CommitCounter)> {
        let own = self.window.clone().and_then(|own| self.pieces.get(own)).unwrap_or_default();
        own.iter().map(|piece| (piece.id().clone(), piece.current_commit())).collect()
    }
}

fn plain(elements: Vec<Element>) -> Vec<Piece> {
    elements.into_iter().map(Piece::Plain).collect()
}

fn fit(piece: &Piece, renderer: &mut Renderer) -> Fit {
    let Some(UnderlyingStorage::Wayland(buffer)) = piece.underlying_storage(renderer.gles()) else { return None };
    get_dmabuf(buffer).ok().map(|dmabuf| (dmabuf.format(), dmabuf.size()))
}

/// The same frame with no blur in the first quads, which would read the window behind them.
fn without_blur(frame: &Frame, first: usize) -> Frame {
    let mut frame = frame.clone();
    for quad in frame.quads.iter_mut().take(first) {
        if let Paint::Material { color, .. } = quad.paint {
            quad.paint = Paint::Color(color);
        }
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_xrgb_window_does_not_disqualify_a_fullscreen_game_under_the_pointer() {
        let game = Some(Fourcc::Xrgb2101010);
        let window = (Some(Fourcc::Xrgb8888), true);
        assert!(!visible_xrgb([(game, true), window].into_iter()));
        assert!(visible_xrgb([(game, false), window].into_iter()));
        assert!(visible_xrgb([window, (game, true)].into_iter()));
    }
}
