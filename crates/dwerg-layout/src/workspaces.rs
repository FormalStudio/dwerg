//! Which workspaces there are, on which output, and what moves when that changes.

use crate::{
    Desktop, Displays, Given, Output, OutputId, Rect, WindowId, Workspace, WorkspaceId, desktop::Screen, rules::trim,
};

impl Desktop {
    pub(crate) fn primary(&self) -> OutputId {
        let wanted = self.rules.primary.filter(|id| self.screens.contains_key(id));
        wanted.or_else(|| self.order.first().copied()).unwrap_or(OutputId::UNSEEN)
    }

    /// The output of a workspace. Every window's workspace has one.
    pub(crate) fn output_of(&self, workspace: WorkspaceId) -> OutputId {
        self.workspaces.iter().find(|w| w.id == workspace).map_or(self.led, |w| w.output)
    }

    pub(crate) fn row(&self, output: OutputId) -> Vec<WorkspaceId> {
        self.workspaces(output).map(|w| w.id).collect()
    }

    fn create(&mut self, output: OutputId, at: usize) -> WorkspaceId {
        let id = WorkspaceId::nth(self.next_workspace);
        self.next_workspace = self.next_workspace.saturating_add(1);
        self.workspaces.insert(at, Workspace { id, output, windows: Vec::new() });
        id
    }

    fn append(&mut self, output: OutputId) -> WorkspaceId {
        self.create(output, self.workspaces.len())
    }

    /// A new workspace in front of another, and one on each other output that switches with it.
    pub(crate) fn insert_workspace(&mut self, before: WorkspaceId) -> Option<WorkspaceId> {
        let at = self.workspaces.iter().position(|w| w.id == before)?;
        let output = self.workspaces[at].output;
        let single = self.rules.displays == Displays::Primary && output != self.primary();
        if single || self.rules.count.fixed().is_some() {
            return None;
        }
        let index = self.row(output).iter().position(|id| *id == before)?;
        if self.rules.displays == Displays::Together {
            let others: Vec<_> = self.screens.keys().copied().filter(|other| *other != output).collect();
            for other in others {
                let behind = self.row(other).get(index).copied();
                let at = self.workspaces.iter().position(|w| Some(w.id) == behind).unwrap_or(self.workspaces.len());
                self.create(other, at);
            }
        }
        let at = self.workspaces.iter().position(|w| w.id == before)?;
        Some(self.create(output, at))
    }

    /// Makes a workspace the one its output shows, and its neighbours those of the outputs that switch with it.
    pub(crate) fn show(&mut self, workspace: WorkspaceId) {
        let output = self.output_of(workspace);
        let index = self.row(output).iter().position(|id| *id == workspace);
        let rows: Vec<_> = self.screens.keys().map(|id| (*id, self.row(*id))).collect();
        for (id, row) in rows {
            let active = if id == output {
                Some(workspace)
            } else if self.rules.displays == Displays::Together {
                index.and_then(|index| row.get(index).copied())
            } else {
                None
            };
            if let (Some(active), Some(screen)) = (active, self.screens.get_mut(&id)) {
                screen.active = active;
            }
        }
    }

    pub(crate) fn move_windows(&mut self, windows: &[WindowId], workspace: WorkspaceId) {
        for id in windows {
            self.windows.entry(*id).and_modify(|w| w.workspace = workspace);
        }
    }

    /// Gives each window that is on another output now, or whose output is elsewhere or has another size, the same place
    /// in it, as far as it has room. That is one step from where the user put it, whatever the outputs and workspaces went
    /// through.
    pub(crate) fn follow_outputs(&mut self, before: &Self, but: Option<WindowId>) {
        for id in self.windows.keys().copied().filter(|id| Some(*id) != but).collect::<Vec<_>>() {
            let Some(was) = before.windows.get(&id) else { continue };
            let Some(on) = self.windows.get(&id).map(|w| self.output_of(w.workspace)) else { continue };
            let (from, to) = (&before.screens[&before.output_of(was.workspace)].output, &self.screens[&on].output);
            // An output that is only elsewhere takes its windows along, also those that are partly outside.
            let same = from.id == to.id || [from.id, to.id].contains(&OutputId::UNSEEN);
            let same = same && from.rect.size() == to.rect.size() || from.rect == to.rect;
            let (x, y, area) = (to.rect.x - from.rect.x, to.rect.y - from.rect.y, to.work_area());
            // The one that nobody sees stands for the last that somebody saw.
            let known = |desktop: &Self, id| if id == OutputId::UNSEEN { desktop.unseen } else { id };
            let (output, to_output) = (known(before, from.id), known(self, to.id));
            let seen =
                |place: Rect| to.id != OutputId::UNSEEN && self.screens.values().any(|s| s.output.rect.meets(place));
            // It was seen on another output only, which had gone.
            let returns = |given: Given| {
                let place = Rect { x: given.place.x + to.rect.x, y: given.place.y + to.rect.y, ..given.place };
                (given.output == to_output && given.size == to.rect.size() && seen(place)).then_some(place)
            };
            let follow = |rect: &mut Rect, given: &mut Option<Given>| {
                if let Some(place) = given.filter(|_| same).and_then(returns) {
                    (*rect, *given) = (place, None);
                    return;
                }
                if same {
                    *rect = Rect { x: rect.x + x, y: rect.y + y, ..*rect };
                    return;
                }
                let is = Rect { x: rect.x - from.rect.x, y: rect.y - from.rect.y, ..*rect };
                let own = given.unwrap_or(Given { place: is, output, size: from.rect.size() });
                *rect = Rect { x: own.place.x + to.rect.x, y: own.place.y + to.rect.y, ..own.place };
                let is_back = own.output == to_output && own.size == to.rect.size();
                *given = (!is_back).then_some(own);
                if !is_back {
                    *rect = rect.moved_into(area);
                }
            };
            if let Some(held) = self.held.as_mut().filter(|held| held.window == id) {
                follow(&mut held.rect, &mut held.given);
            }
            if let Some(window) = self.windows.get_mut(&id) {
                if window.restore.is_some() {
                    window.rect = Rect { x: window.rect.x + x, y: window.rect.y + y, ..window.rect };
                }
                follow(window.restore.as_mut().unwrap_or(&mut window.rect), &mut window.given);
            }
        }
    }

    pub(crate) fn move_family(&mut self, id: WindowId, workspace: WorkspaceId) {
        if self.workspaces.iter().any(|w| w.id == workspace) {
            let family = self.family(id);
            let all: Vec<_> = self.windows.keys().copied().filter(|other| self.family(*other) == family).collect();
            if family.is_some() {
                let from_elsewhere = |id: &&WindowId| self.windows[*id].workspace != workspace;
                let mut new: Vec<_> = all.iter().filter(from_elsewhere).copied().collect();
                new.sort_by_key(|id| self.windows[id].opened);
                for id in new {
                    self.comes_last(id);
                    self.homes.forget(id);
                }
                self.move_windows(&all, workspace);
            }
        }
    }

    pub(crate) fn on(&self, workspace: WorkspaceId) -> Vec<WindowId> {
        self.windows.values().filter(|w| w.workspace == workspace).map(|w| w.id).collect()
    }

    /// Moves a workspace with its windows to another output.
    fn send(&mut self, workspace: WorkspaceId, to: OutputId) {
        for workspace in self.workspaces.iter_mut().filter(|w| w.id == workspace) {
            workspace.output = to;
        }
    }

    /// Moves the windows of a workspace to another one and takes it away.
    fn merge(&mut self, from: WorkspaceId, into: WorkspaceId) {
        if from == into {
            return;
        }
        let windows = self.on(from);
        self.move_windows(&windows, into);
        self.workspaces.retain(|w| w.id != from);
        for screen in self.screens.values_mut().filter(|screen| screen.active == from) {
            screen.active = into;
        }
    }

    pub(crate) fn set_outputs(&mut self, outputs: Vec<Output>) {
        let mut set: Vec<Output> = Vec::new();
        for output in outputs {
            if output.id != OutputId::UNSEEN && set.iter().all(|other| other.id != output.id) {
                set.push(output);
            }
        }
        if set.is_empty() {
            self.unseen = if self.led == OutputId::UNSEEN { self.unseen } else { self.led };
            set.push(Output { id: OutputId::UNSEEN, ..self.screens[&self.led].output.clone() });
        }
        self.order = set.iter().map(|output| output.id).collect();
        let gone: Vec<_> = self.screens.keys().copied().filter(|id| !self.order.contains(id)).collect();
        let to = self.rules.primary.filter(|id| self.order.contains(id)).unwrap_or(self.order[0]);
        for output in set {
            let id = output.id;
            if let Some(screen) = self.screens.get_mut(&id) {
                screen.output = output;
            } else if id == to && gone.contains(&self.led) {
                self.replace(self.led, output);
            } else {
                let active = self.append(id);
                self.screens.insert(id, Screen { output, active });
            }
        }
        gone.into_iter().for_each(|id| self.remove_output(id, to));
    }

    /// Another output in place of the primary one, with all that was there.
    fn replace(&mut self, old: OutputId, output: Output) {
        let id = output.id;
        let Some(Screen { active, .. }) = self.screens.remove(&old) else { return };
        self.screens.insert(id, Screen { output, active });
        self.row(old).into_iter().for_each(|workspace| self.send(workspace, id));
        self.led = id;
        if self.current == old {
            self.current = id;
        }
    }

    fn remove_output(&mut self, id: OutputId, to: OutputId) {
        let Some(active) = self.screens.get(&id).map(|screen| screen.active) else { return };
        let (row, shown) = (self.row(id), self.screens[&to].active);
        let (in_use, was_primary) = (self.current == id, self.led == id);
        match self.rules.displays {
            Displays::Together => {
                // One that came in the same command has a single one.
                self.fill(to, row.len());
                let others = self.row(to);
                let number = row.iter().position(|id| *id == active);
                if let Some(number) = number.and_then(|at| others.get(at)).filter(|_| in_use) {
                    self.screens.entry(to).and_modify(|screen| screen.active = *number);
                }
                for (i, workspace) in row.into_iter().enumerate() {
                    self.merge(workspace, others.get(i).copied().unwrap_or(shown));
                }
            }
            Displays::Primary if !was_primary => {
                row.into_iter().for_each(|workspace| self.merge(workspace, shown));
            }
            Displays::Primary => {
                row.into_iter().for_each(|workspace| self.send(workspace, to));
                self.merge(shown, active);
                self.screens.entry(to).and_modify(|screen| screen.active = active);
            }
            Displays::Separate => {
                row.iter().for_each(|workspace| self.send(*workspace, to));
                // With a fixed count the order is that of the numbers.
                if self.rules.count.fixed().is_none() {
                    let (stay, go): (Vec<_>, Vec<_>) =
                        std::mem::take(&mut self.workspaces).into_iter().partition(|w| !row.contains(&w.id));
                    self.workspaces = stay.into_iter().chain(go).collect();
                }
                if in_use {
                    self.screens.entry(to).and_modify(|screen| screen.active = active);
                }
            }
        }
        self.screens.remove(&id);
        if in_use {
            self.current = to;
        }
        if was_primary {
            self.led = to;
        }
    }

    /// Gives every output its workspaces, as the rules say.
    pub(crate) fn share_out(&mut self) {
        let outputs: Vec<_> = self.screens.keys().copied().collect();
        let primary = self.primary();
        let fixed = self.rules.count.fixed();
        if self.led != primary && self.rules.displays == Displays::Primary {
            self.swap(self.led, primary);
        }
        self.led = primary;
        match (self.rules.displays, fixed) {
            (Displays::Separate, Some(count)) => self.share_numbered(count, primary, &outputs),
            (Displays::Separate, None) => {
                for output in outputs {
                    self.fill(output, 1);
                    self.trim_together(&[output]);
                }
            }
            (Displays::Primary, _) => {
                for output in outputs.into_iter().filter(|output| *output != primary) {
                    self.fill(output, 1);
                    let active = self.screens[&output].active;
                    self.row(output).into_iter().for_each(|other| self.merge(other, active));
                }
                self.fill(primary, fixed.unwrap_or(1));
                match fixed {
                    Some(count) => self.cut(primary, count),
                    None => self.trim_together(&[primary]),
                }
            }
            (Displays::Together, _) => {
                let most = outputs.iter().map(|output| self.row(*output).len()).max().unwrap_or(1);
                for output in &outputs {
                    self.fill(*output, fixed.unwrap_or(1).max(most));
                }
                if let Some(count) = fixed {
                    outputs.iter().for_each(|output| self.cut(*output, count));
                }
                self.show(self.screens[&self.current].active);
                if fixed.is_none() {
                    self.trim_together(&outputs);
                }
            }
        }
    }

    /// The first workspaces have numbers, and each number an output.
    fn share_numbered(&mut self, count: usize, primary: OutputId, outputs: &[OutputId]) {
        while self.workspaces.len() < count {
            self.append(primary);
        }
        let numbered: Vec<_> = self.workspaces[..count].iter().map(|w| w.id).collect();
        for (i, workspace) in numbered.iter().enumerate() {
            let own = self.rules.pins.iter().filter(|pin| pin.workspace as usize == i + 1).map(|pin| pin.output);
            let pin = own.into_iter().find(|output| self.screens.contains_key(output));
            self.send(*workspace, pin.unwrap_or(primary));
        }
        for output in outputs {
            self.fill(*output, 1);
            // One that is not numbered is only there for an output that has no other.
            let (numbered, more): (Vec<_>, Vec<_>) =
                self.row(*output).into_iter().partition(|id| numbered.contains(id));
            let active = self.screens[output].active;
            let shown = numbered.iter().copied().find(|id| *id == active);
            let shown = shown.or_else(|| self.shown_last(*output).filter(|id| numbered.contains(id)));
            let kept = shown.or_else(|| self.used_last(&numbered)).or(more.first().copied());
            if let Some(kept) = kept {
                more.into_iter().for_each(|workspace| self.merge(workspace, kept));
            }
        }
    }

    /// Gives an output at least that many workspaces, and sees that it shows one of them.
    fn fill(&mut self, output: OutputId, count: usize) {
        while self.workspaces(output).count() < count {
            self.append(output);
        }
        let row = self.row(output);
        if row.contains(&self.screens[&output].active) {
            return;
        }
        if let (Some(active), Some(screen)) =
            (self.shown_last(output).or_else(|| self.used_last(&row)), self.screens.get_mut(&output))
        {
            screen.active = active;
        }
    }

    /// The workspace of the window in use last, or the first one.
    fn used_last(&self, row: &[WorkspaceId]) -> Option<WorkspaceId> {
        let used = self.used().filter(|w| row.contains(&w.workspace)).last().map(|w| w.workspace);
        used.or(row.first().copied())
    }

    /// Takes away the workspaces from `count` on. Their windows go to the last one that stays.
    fn cut(&mut self, output: OutputId, count: usize) {
        let row = self.row(output);
        if let Some(last) = row.get(count - 1) {
            row[count..].iter().for_each(|workspace| self.merge(*workspace, *last));
        }
    }

    /// Dynamic workspaces, of one output or of several that have the same number and switch together.
    fn trim_together(&mut self, outputs: &[OutputId]) {
        let rows: Vec<_> = outputs.iter().map(|output| (*output, self.row(*output))).collect();
        let Some((first, row)) = rows.first() else { return };
        let active = row.iter().position(|id| *id == self.screens[first].active).unwrap_or(0);
        let counts = |id: WindowId| self.windows[&id].standing.is_listed() && !self.is_sticky(id);
        let occupied: Vec<_> =
            (0..row.len()).map(|i| rows.iter().any(|(_, row)| self.on(row[i]).into_iter().any(counts))).collect();
        let (keep, more) = trim(&occupied, active);
        for (output, row) in rows {
            for (workspace, _) in row.into_iter().zip(&keep).filter(|(_, keep)| !**keep) {
                self.merge(workspace, self.screens[&output].active);
            }
            for _ in 0..more {
                self.append(output);
            }
        }
    }

    /// Another output is the primary one: the two change their workspaces.
    fn swap(&mut self, a: OutputId, b: OutputId) {
        if !self.screens.contains_key(&a) {
            return;
        }
        let (row_a, row_b) = (self.row(a), self.row(b));
        let (active_a, active_b) = (self.screens[&a].active, self.screens[&b].active);
        row_a.into_iter().for_each(|workspace| self.send(workspace, b));
        row_b.into_iter().for_each(|workspace| self.send(workspace, a));
        self.screens.entry(a).and_modify(|screen| screen.active = active_b);
        self.screens.entry(b).and_modify(|screen| screen.active = active_a);
    }
}
