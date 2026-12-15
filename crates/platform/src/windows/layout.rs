//! Explorer's private layouts. Siblings are ordered front to back.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Progman,
    Worker,
    Icons,
    Wallpaper,
}

use Kind::*;

/// (window, direct parent or zero for top-level, role).
pub(super) type Window = (usize, usize, Kind);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Slot {
    pub parent: usize,
    pub after: usize,
    icons: usize,
    worker: usize,
}

fn unique(mut matches: impl Iterator<Item = Window>) -> Option<Window> {
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

pub(super) fn select(tree: &[Window]) -> Option<Slot> {
    let (icons, host, _) = unique(tree.iter().copied().filter(|w| w.2 == Icons))?;
    let index = tree
        .iter()
        .position(|w| w.0 == host && w.1 == 0 && matches!(w.2, Worker | Progman))?;
    let below = &tree[index + 1..];
    if tree[index].2 == Progman && tree.iter().any(|w| w.1 == host && w.2 == Worker) {
        if below.iter().any(|w| w.1 == 0 && w.2 == Worker) {
            return None;
        }
        let (worker, _, _) = unique(
            tree.iter()
                .copied()
                .filter(|w| w.1 == host && w.2 == Worker),
        )?;
        return above(tree, icons, worker).then_some(Slot {
            parent: host,
            after: icons,
            icons,
            worker,
        });
    }
    let (worker, _, _) = unique(below.iter().copied().filter(|w| w.1 == 0 && w.2 == Worker))?;
    Some(Slot {
        parent: worker,
        after: 0,
        icons,
        worker,
    })
}

fn above(tree: &[Window], a: usize, b: usize) -> bool {
    tree.iter().position(|w| w.0 == a) < tree.iter().position(|w| w.0 == b)
}

impl Slot {
    #[cfg(windows)]
    pub fn watched(self) -> [usize; 3] {
        [self.parent, self.icons, self.worker]
    }

    pub fn verified(self, tree: &[Window], surface: usize) -> bool {
        select(tree) == Some(self)
            && tree.contains(&(surface, self.parent, Wallpaper))
            && (self.after == 0
                || (above(tree, self.icons, surface) && above(tree, surface, self.worker)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raised_requires_wallpaper_between_icons_and_worker() {
        let mut tree = vec![(1, 0, Progman), (2, 1, Icons), (3, 1, Worker)];
        let slot = select(&tree).unwrap();
        assert_eq!((slot.parent, slot.after), (1, 2));
        tree.insert(2, (4, 1, Wallpaper));
        assert!(slot.verified(&tree, 4));
        tree.swap(1, 2);
        assert!(!slot.verified(&tree, 4));
        tree.swap(1, 2);
        tree.swap(2, 3);
        assert!(!slot.verified(&tree, 4));
        tree.pop();
        assert!(!slot.verified(&tree, 4));
    }

    #[test]
    fn ambiguous_hosts_are_not_attachment_points() {
        let classic = [(1, 0, Progman), (2, 1, Icons), (3, 0, Worker)];
        assert!(select(&classic).is_some());
        for extra in [(4, 3, Icons), (4, 0, Worker), (4, 1, Worker)] {
            let mut tree = classic.to_vec();
            tree.push(extra);
            assert!(select(&tree).is_none());
        }
        assert!(select(&classic[..2]).is_none());
        assert!(select(&[(1, 0, Progman), (3, 1, Worker), (2, 1, Icons)]).is_none());
    }

    #[test]
    fn classic_uses_worker_below_the_icon_host_not_the_host_itself() {
        let mut tree = vec![
            (1, 0, Worker),
            (2, 1, Icons),
            (3, 0, Worker),
            (4, 0, Progman),
        ];
        let slot = select(&tree).unwrap();
        assert_eq!((slot.parent, slot.after), (3, 0));
        tree.push((5, 3, Wallpaper));
        assert!(slot.verified(&tree, 5));
        tree.swap(0, 2);
        assert!(!slot.verified(&tree, 5));
    }
}
