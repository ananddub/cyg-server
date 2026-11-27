//! Who may see what: node guards and per-player views, indexed in both directions
//! so that no lookup has to scan the whole state.

use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

/// Nodes one player's view may contain.
const MAX_VIEW_NODES: usize = 4_096;
/// View changes queued between two flushes.
const MAX_VIEW_CHANGES: usize = 8_192;

/// View nodes a player needs, all of them, to receive an item.
pub(super) type Requirements = [Option<i32>; 2];

pub(super) struct ViewChange {
    pub player: i32,
    pub node: i32,
    pub added: bool,
}

#[derive(Default)]
pub(super) struct Views {
    /// Node -> view node a player needs in order to receive it at all.
    guards: FxHashMap<i32, i32>,
    /// Reverse of `guards`.
    guarded: FxHashMap<i32, FxHashSet<i32>>,
    /// Player -> nodes in their view.
    players: FxHashMap<i32, FxHashSet<i32>>,
    /// Reverse of `players`.
    viewers: FxHashMap<i32, SmallVec<[i32; 4]>>,
    /// Changes since the last flush.
    pub changes: Vec<ViewChange>,
}

impl Views {
    pub fn guard_of(&self, node: i32) -> Option<i32> {
        self.guards.get(&node).copied()
    }

    /// Nodes hidden from everyone who cannot view `owner`.
    pub fn guarded_by(&self, owner: i32) -> impl Iterator<Item = i32> + '_ {
        self.guarded.get(&owner).into_iter().flatten().copied()
    }

    /// Returns `false` if `node` already had this guard.
    pub fn set_guard(&mut self, node: i32, owner: i32) -> bool {
        match self.guards.insert(node, owner) {
            Some(old) if old == owner => return false,
            Some(old) => self.unlink(old, node),
            None => {}
        }
        self.guarded.entry(owner).or_default().insert(node);
        true
    }

    fn unlink(&mut self, owner: i32, node: i32) {
        if let Some(nodes) = self.guarded.get_mut(&owner) {
            nodes.remove(&node);
            if nodes.is_empty() {
                self.guarded.remove(&owner);
            }
        }
    }

    /// Players whose view contains `node`.
    pub fn viewers(&self, node: i32) -> &[i32] {
        self.viewers.get(&node).map_or(&[], |v| v.as_slice())
    }

    pub fn sees(&self, player: i32, node: i32) -> bool {
        self.players.get(&player).is_some_and(|v| v.contains(&node))
    }

    pub fn allows(&self, player: i32, required: Requirements) -> bool {
        required.iter().flatten().all(|&node| self.sees(player, node))
    }

    /// Returns `false` if a limit kept the node out of the view.
    pub fn add(&mut self, player: i32, node: i32) -> bool {
        if self.changes.len() >= MAX_VIEW_CHANGES {
            return false;
        }
        let nodes = self.players.entry(player).or_default();
        if nodes.contains(&node) {
            return true;
        }
        if nodes.len() >= MAX_VIEW_NODES {
            return false;
        }
        nodes.insert(node);
        self.viewers.entry(node).or_default().push(player);
        self.changes.push(ViewChange {
            player,
            node,
            added: true,
        });
        true
    }

    /// Returns `false` if the change has to wait.
    pub fn remove(&mut self, player: i32, node: i32) -> bool {
        if self.changes.len() >= MAX_VIEW_CHANGES {
            return false;
        }
        if self
            .players
            .get_mut(&player)
            .is_some_and(|nodes| nodes.remove(&node))
        {
            self.drop_viewer(node, player);
            self.changes.push(ViewChange {
                player,
                node,
                added: false,
            });
        }
        true
    }

    fn drop_viewer(&mut self, node: i32, player: i32) {
        if let Some(viewers) = self.viewers.get_mut(&node) {
            viewers.retain(|&mut p| p != player);
            if viewers.is_empty() {
                self.viewers.remove(&node);
            }
        }
    }

    pub fn forget_player(&mut self, player: i32) {
        for node in self.players.remove(&player).unwrap_or_default() {
            self.drop_viewer(node, player);
        }
        self.changes.retain(|change| change.player != player);
    }

    /// A node ceased to exist.
    pub fn forget_node(&mut self, node: i32) {
        if let Some(owner) = self.guards.remove(&node) {
            self.unlink(owner, node);
        }
        for player in self.viewers.remove(&node).unwrap_or_default() {
            if let Some(nodes) = self.players.get_mut(&player) {
                nodes.remove(&node);
            }
        }
    }
}
