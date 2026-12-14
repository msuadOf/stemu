use super::{PlanEntry, PlanId};
use std::collections::BTreeMap;
use std::sync::Arc;

/// 压缩 radix 树。只为实际有分歧的位建立分支，整份计划仅在叶子中存放一次。
#[derive(Clone, Default, Debug, Eq, PartialEq)]
pub(super) struct PlanRecords {
    root: Option<Arc<Node>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Node {
    Branch { bit: u32, children: [Arc<Node>; 2] },
    Leaf(Box<(PlanId, PlanEntry)>),
}

// 从最高位开始分叉，左子树先遍历即为 owner、sequence 的数值顺序。
fn direction(key: u128, bit: u32) -> usize {
    ((key >> (127 - bit)) & 1) as usize
}

impl Node {
    fn leaf(id: PlanId, plan: PlanEntry) -> Arc<Self> {
        Arc::new(Self::Leaf(Box::new((id, plan))))
    }

    fn lookup(&self, key: u128) -> &(PlanId, PlanEntry) {
        match self {
            Self::Leaf(row) => row,
            Self::Branch { bit, children } => children[direction(key, *bit)].lookup(key),
        }
    }

    fn iter(&self) -> Box<dyn Iterator<Item = (&PlanId, &PlanEntry)> + '_> {
        match self {
            Self::Leaf(row) => Box::new(std::iter::once((&row.0, &row.1))),
            Self::Branch { children, .. } => {
                Box::new(children.iter().flat_map(|child| child.iter()))
            }
        }
    }
}

impl PlanRecords {
    #[cfg(test)]
    pub(super) fn node_count(&self) -> usize {
        fn count(node: &Node) -> usize {
            match node {
                Node::Leaf(_) => 1,
                Node::Branch { children, .. } => 1 + count(&children[0]) + count(&children[1]),
            }
        }
        self.root.as_deref().map_or(0, count)
    }

    pub(super) fn get(&self, id: &PlanId) -> Option<&PlanEntry> {
        let row = self
            .root
            .as_ref()?
            .lookup(u128::from_be_bytes(id.key_bytes()));
        (row.0 == *id).then_some(&row.1)
    }

    pub(super) fn get_mut(&mut self, id: &PlanId) -> Option<&mut PlanEntry> {
        self.get(id)?;
        let key = u128::from_be_bytes(id.key_bytes());
        let mut node = self.root.as_mut()?;
        loop {
            match Arc::make_mut(node) {
                Node::Leaf(row) => return Some(&mut row.1),
                Node::Branch { bit, children } => node = &mut children[direction(key, *bit)],
            }
        }
    }

    pub(super) fn insert(&mut self, id: PlanId, plan: PlanEntry) {
        let Some(mut node) = self.root.as_mut() else {
            self.root = Some(Node::leaf(id, plan));
            return;
        };
        let key = u128::from_be_bytes(id.key_bytes());
        let other = node.lookup(key).0;
        let split = (key ^ u128::from_be_bytes(other.key_bytes())).leading_zeros();
        // 找到首个不同位的插入位置。相同编号沿原路径替换叶子。
        while matches!(node.as_ref(), Node::Branch { bit, .. } if *bit < split) {
            let Node::Branch { bit, children } = Arc::make_mut(node) else {
                unreachable!()
            };
            node = &mut children[direction(key, *bit)];
        }
        let new = Node::leaf(id, plan);
        if id == other {
            *node = new;
        } else {
            let mut children = [new, Arc::clone(node)];
            if direction(key, split) == 1 {
                children.swap(0, 1);
            }
            *node = Arc::new(Node::Branch {
                bit: split,
                children,
            });
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&PlanId, &PlanEntry)> {
        self.root.iter().flat_map(|node| node.iter())
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &PlanId> {
        self.iter().map(|(id, _)| id)
    }
}

impl From<BTreeMap<PlanId, PlanEntry>> for PlanRecords {
    fn from(plans: BTreeMap<PlanId, PlanEntry>) -> Self {
        let mut records = Self::default();
        for (id, plan) in plans {
            records.insert(id, plan);
        }
        records
    }
}

impl serde::Serialize for PlanRecords {
    fn serialize<Serializer: serde::Serializer>(
        &self,
        serializer: Serializer,
    ) -> Result<Serializer::Ok, Serializer::Error> {
        use serde::ser::SerializeSeq;
        let mut entries = serializer.serialize_seq(None)?;
        for (_, plan) in self.iter() {
            entries.serialize_element(plan)?;
        }
        entries.end()
    }
}
