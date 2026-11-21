use super::{HashMap, HashSet, RowOrder, TopicId, TopicTrie};
use domain::MessageId;

/// A row in a filtered tree. A structural ancestor need not match the query.
#[derive(Clone, Copy)]
pub struct FilteredRow {
    pub id: TopicId,
    pub depth: usize,
    pub has_children: bool,
    pub expanded: bool,
    pub matched: bool,
}

impl TopicTrie {
    /// Iterate published topics without allocating a full list or visiting payload history.
    pub fn searchable_topics(&self) -> impl Iterator<Item = (TopicId, Option<MessageId>)> + '_ {
        self.nodes
            .iter()
            .enumerate()
            .skip(1)
            .filter_map(|(index, node)| {
                node.terminal.then_some((
                    TopicId(index as u64),
                    node.direct_latest.filter(|_| node.direct_has_payload),
                ))
            })
    }

    /// Project matches onto the original IDs. Stop walking a path as soon as it
    /// rejoins an ancestor already in the projection, even for very deep topics.
    pub fn filtered_rows(
        &self,
        matches: &[TopicId],
        order: RowOrder,
        overrides: &HashMap<TopicId, bool>,
    ) -> Vec<FilteredRow> {
        let matched: HashSet<_> = matches.iter().copied().collect();
        let mut included = HashSet::new();
        let mut children = HashMap::<TopicId, Vec<TopicId>>::new();
        for &id in matches {
            let mut child = id;
            while let Some(parent) = self.node(child).and_then(|node| node.parent) {
                if !included.insert(child) {
                    break;
                }
                children.entry(parent).or_default().push(child);
                child = parent;
            }
        }
        for siblings in children.values_mut() {
            order.sort(self, siblings);
        }
        // Electron opens narrow result branches automatically and leaves wide
        // groups folded. The synthetic broker root is always traversed.
        let target = (7. - (matches.len().max(1) as f64).ln()).max(0.) * 2.;
        let limit = [0, 2, 5, 15]
            .into_iter()
            .min_by(|&left, &right| {
                (left as f64 - target)
                    .abs()
                    .total_cmp(&(right as f64 - target).abs())
            })
            .unwrap_or(0);
        let mut pending: Vec<_> = children
            .get(&TopicId(0))
            .into_iter()
            .flatten()
            .rev()
            .map(|&id| (id, 0))
            .collect();
        let mut rows = Vec::new();
        while let Some((id, depth)) = pending.pop() {
            let branches = children.get(&id);
            let expanded = branches.is_some_and(|branches| {
                overrides
                    .get(&id)
                    .copied()
                    .unwrap_or(branches.len() <= limit)
            });
            rows.push(FilteredRow {
                id,
                depth,
                has_children: branches.is_some(),
                expanded,
                matched: matched.contains(&id),
            });
            if let Some(branches) = branches.filter(|_| expanded) {
                pending.extend(branches.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        rows
    }
}
