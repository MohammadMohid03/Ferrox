//! Fixed-capacity crit-bit (PATRICIA) tree over 128-bit order ids.
//!
//! One tree holds one side of the book. Nodes live in a flat array inside a
//! zero-copy account, linked by `u32` indices, so no heap allocation is ever
//! needed on-chain.
//!
//! # Why crit-bit
//! - Insert, remove and exact lookup cost `O(depth)`, and depth is bounded by
//!   the key width (each inner node on a path has a strictly larger
//!   `prefix_len`, so at most 128 of them). Nothing is shifted in memory and
//!   no rebalancing is required.
//! - Leaves keep a stable index for their whole life, so callers can mutate a
//!   leaf in place (partial fills) without re-inserting it.
//!
//! # Layout
//! `n` leaves use exactly `2n - 1` nodes, so a pool of
//! `2 * MAX_ORDERS_PER_SIDE - 1` nodes can never run out before the leaf
//! limit is hit. A zero-initialised tree is a valid empty tree:
//! `leaf_count == 0` means empty and the unused part of the pool is handed
//! out by `bump_index`.

use bytemuck::{cast_mut, cast_ref, Pod, Zeroable};

use crate::error::{CoreError, CoreResult};
use crate::units::PodU128;

/// Maximum resting orders per book side.
pub const MAX_ORDERS_PER_SIDE: usize = 512;
/// Size of the node pool.
pub const NODE_CAPACITY: usize = 2 * MAX_ORDERS_PER_SIDE - 1;
/// Sentinel "no node" index.
pub const NIL: u32 = u32::MAX;
/// Maximum crit-bit depth plus headroom for the iteration stack.
const ITER_STACK: usize = 130;

// Tag 0 marks never-used (zeroed) nodes.
const TAG_INNER: u32 = 1;
const TAG_LEAF: u32 = 2;
const TAG_FREE: u32 = 3;

/// Untyped 80-byte node slot.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct AnyNode {
    tag: u32,
    _pad: u32,
    data: [u64; 9],
}

/// Internal node: routes on bit `prefix_len` (counted from the MSB).
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct InnerNode {
    tag: u32,
    /// Number of leading bits shared by every key in this subtree.
    prefix_len: u32,
    /// Any key from the subtree; only its first `prefix_len` bits matter.
    key: PodU128,
    /// `children[b]` holds keys whose bit `prefix_len` equals `b`.
    children: [u32; 2],
    _reserved: [u64; 6],
}

/// A resting order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct LeafNode {
    tag: u32,
    _pad: u32,
    /// Order id (price-time priority key).
    pub key: PodU128,
    /// Address of the owner's open-orders account.
    pub owner: [u8; 32],
    /// Remaining quantity in base lots.
    pub quantity: u64,
    /// Client-supplied id, echoed in events.
    pub client_order_id: u64,
    /// Unix timestamp at placement.
    pub timestamp: u64,
}

impl LeafNode {
    /// Creates a leaf for insertion.
    #[must_use]
    pub fn new(
        key: u128,
        owner: [u8; 32],
        quantity: u64,
        client_order_id: u64,
        timestamp: u64,
    ) -> Self {
        Self {
            tag: TAG_LEAF,
            _pad: 0,
            key: key.into(),
            owner,
            quantity,
            client_order_id,
            timestamp,
        }
    }

    /// The order id as a `u128`.
    #[must_use]
    pub fn key_u128(&self) -> u128 {
        self.key.get()
    }
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct FreeNode {
    tag: u32,
    next: u32,
    _reserved: [u64; 9],
}

const _: () = assert!(core::mem::size_of::<AnyNode>() == 80);
const _: () = assert!(core::mem::size_of::<InnerNode>() == 80);
const _: () = assert!(core::mem::size_of::<LeafNode>() == 80);
const _: () = assert!(core::mem::size_of::<FreeNode>() == 80);

/// One side of the order book.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct CritbitTree {
    root: u32,
    leaf_count: u32,
    free_list_head: u32,
    free_list_len: u32,
    bump_index: u32,
    _pad: u32,
    nodes: [AnyNode; NODE_CAPACITY],
}

/// Number of leading bits two keys share (128 when equal).
#[inline]
fn shared_prefix_len(a: u128, b: u128) -> u32 {
    (a ^ b).leading_zeros()
}

/// Bit `pos` of `key`, counted from the most significant bit.
#[inline]
fn bit_at(key: u128, pos: u32) -> usize {
    debug_assert!(pos < 128);
    ((key >> (127 - pos)) & 1) as usize
}

impl CritbitTree {
    /// Number of resting orders.
    #[must_use]
    pub fn len(&self) -> usize {
        self.leaf_count as usize
    }

    /// `true` when no orders rest on this side.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.leaf_count == 0
    }

    /// `true` when no more orders fit.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.len() >= MAX_ORDERS_PER_SIDE
    }

    fn tag(&self, idx: u32) -> u32 {
        self.nodes[idx as usize].tag
    }

    fn inner(&self, idx: u32) -> &InnerNode {
        cast_ref(&self.nodes[idx as usize])
    }

    fn inner_mut(&mut self, idx: u32) -> &mut InnerNode {
        cast_mut(&mut self.nodes[idx as usize])
    }

    fn leaf_unchecked(&self, idx: u32) -> &LeafNode {
        cast_ref(&self.nodes[idx as usize])
    }

    /// The leaf at `handle`, if that slot currently holds a leaf.
    #[must_use]
    pub fn leaf(&self, handle: u32) -> Option<&LeafNode> {
        let node = self.nodes.get(handle as usize)?;
        (node.tag == TAG_LEAF).then(|| cast_ref(node))
    }

    /// Mutable access to the leaf at `handle`.
    ///
    /// Callers may change `quantity`, `client_order_id` and `timestamp`;
    /// changing `key` would corrupt the tree, so it is not exposed mutably
    /// through any other API and must not be modified here.
    pub fn leaf_mut(&mut self, handle: u32) -> Option<&mut LeafNode> {
        let node = self.nodes.get_mut(handle as usize)?;
        if node.tag == TAG_LEAF {
            Some(cast_mut(node))
        } else {
            None
        }
    }

    fn alloc(&mut self, node: AnyNode) -> CoreResult<u32> {
        let idx = if self.free_list_len > 0 {
            let idx = self.free_list_head;
            let free: &FreeNode = cast_ref(&self.nodes[idx as usize]);
            if free.tag != TAG_FREE {
                return Err(CoreError::InvariantViolation);
            }
            self.free_list_head = free.next;
            self.free_list_len -= 1;
            idx
        } else if (self.bump_index as usize) < NODE_CAPACITY {
            let idx = self.bump_index;
            self.bump_index += 1;
            idx
        } else {
            return Err(CoreError::BookFull);
        };
        self.nodes[idx as usize] = node;
        Ok(idx)
    }

    fn free(&mut self, idx: u32) {
        let next = if self.free_list_len > 0 {
            self.free_list_head
        } else {
            NIL
        };
        self.nodes[idx as usize] = bytemuck::cast(FreeNode {
            tag: TAG_FREE,
            next,
            _reserved: [0; 9],
        });
        self.free_list_head = idx;
        self.free_list_len += 1;
    }

    /// Inserts a leaf and returns its handle.
    ///
    /// # Errors
    /// [`CoreError::BookFull`] at capacity, [`CoreError::DuplicateOrderId`]
    /// if the key is present. The tree is unchanged on error.
    pub fn insert(&mut self, leaf: LeafNode) -> CoreResult<u32> {
        if self.is_full() {
            return Err(CoreError::BookFull);
        }
        let key = leaf.key_u128();
        let mut leaf = leaf;
        leaf.tag = TAG_LEAF;
        if self.is_empty() {
            let handle = self.alloc(bytemuck::cast(leaf))?;
            self.root = handle;
            self.leaf_count = 1;
            return Ok(handle);
        }

        // Descend while the new key agrees with each inner node's prefix.
        let mut parent: Option<(u32, usize)> = None;
        let mut cur = self.root;
        let shared = loop {
            match self.tag(cur) {
                TAG_INNER => {
                    let inner = self.inner(cur);
                    let shared = shared_prefix_len(inner.key.get(), key);
                    if shared >= inner.prefix_len {
                        let b = bit_at(key, inner.prefix_len);
                        parent = Some((cur, b));
                        cur = inner.children[b];
                        continue;
                    }
                    break shared;
                }
                TAG_LEAF => {
                    let existing = self.leaf_unchecked(cur).key_u128();
                    if existing == key {
                        return Err(CoreError::DuplicateOrderId);
                    }
                    break shared_prefix_len(existing, key);
                }
                _ => return Err(CoreError::InvariantViolation),
            }
        };

        // Split: a new inner node at the first differing bit takes `cur`'s
        // place, with the new leaf and `cur` as children.
        let new_leaf = self.alloc(bytemuck::cast(leaf))?;
        let new_bit = bit_at(key, shared);
        let mut children = [0u32; 2];
        children[new_bit] = new_leaf;
        children[1 - new_bit] = cur;
        let inner = InnerNode {
            tag: TAG_INNER,
            prefix_len: shared,
            key: key.into(),
            children,
            _reserved: [0; 6],
        };
        let inner_idx = match self.alloc(bytemuck::cast(inner)) {
            Ok(idx) => idx,
            Err(e) => {
                self.free(new_leaf);
                return Err(e);
            }
        };
        match parent {
            None => self.root = inner_idx,
            Some((p, b)) => self.inner_mut(p).children[b] = inner_idx,
        }
        self.leaf_count += 1;
        Ok(new_leaf)
    }

    /// Finds the handle of the leaf with `key`.
    #[must_use]
    pub fn find(&self, key: u128) -> Option<u32> {
        if self.is_empty() {
            return None;
        }
        let mut cur = self.root;
        loop {
            match self.tag(cur) {
                TAG_INNER => {
                    let inner = self.inner(cur);
                    cur = inner.children[bit_at(key, inner.prefix_len)];
                }
                TAG_LEAF => {
                    return (self.leaf_unchecked(cur).key_u128() == key).then_some(cur);
                }
                _ => return None,
            }
        }
    }

    /// Removes and returns the leaf with `key`.
    pub fn remove(&mut self, key: u128) -> Option<LeafNode> {
        if self.is_empty() {
            return None;
        }
        let mut grandparent: Option<(u32, usize)> = None;
        let mut parent: Option<(u32, usize)> = None;
        let mut cur = self.root;
        loop {
            match self.tag(cur) {
                TAG_INNER => {
                    let inner = self.inner(cur);
                    let b = bit_at(key, inner.prefix_len);
                    grandparent = parent;
                    parent = Some((cur, b));
                    cur = inner.children[b];
                }
                TAG_LEAF => break,
                _ => return None,
            }
        }
        let leaf = *self.leaf_unchecked(cur);
        if leaf.key_u128() != key {
            return None;
        }
        match parent {
            None => self.root = NIL,
            Some((p, b)) => {
                // The parent disappears; its other child moves up a level.
                let sibling = self.inner(p).children[1 - b];
                match grandparent {
                    None => self.root = sibling,
                    Some((g, gb)) => self.inner_mut(g).children[gb] = sibling,
                }
                self.free(p);
            }
        }
        self.free(cur);
        self.leaf_count -= 1;
        Some(leaf)
    }

    fn extreme(&self, dir: usize) -> Option<u32> {
        if self.is_empty() {
            return None;
        }
        let mut cur = self.root;
        loop {
            match self.tag(cur) {
                TAG_INNER => cur = self.inner(cur).children[dir],
                TAG_LEAF => return Some(cur),
                _ => return None,
            }
        }
    }

    /// Handle of the leaf with the smallest key.
    #[must_use]
    pub fn min_leaf(&self) -> Option<u32> {
        self.extreme(0)
    }

    /// Handle of the leaf with the largest key.
    #[must_use]
    pub fn max_leaf(&self) -> Option<u32> {
        self.extreme(1)
    }

    /// Iterates `(handle, leaf)` in ascending or descending key order.
    #[must_use]
    pub fn iter(&self, ascending: bool) -> Iter<'_> {
        let mut it = Iter {
            tree: self,
            stack: [NIL; ITER_STACK],
            len: 0,
            first: usize::from(!ascending),
        };
        if !self.is_empty() {
            it.stack[0] = self.root;
            it.len = 1;
        }
        it
    }

    /// Checks structural invariants; intended for tests and off-chain audits.
    ///
    /// Verifies that leaves are reachable exactly once, keys are sorted and
    /// unique, every inner node's prefix is consistent with its subtree, and
    /// node accounting (`leaf`, `inner`, `free`, unused) adds up.
    pub fn check_invariants(&self) -> CoreResult<()> {
        let mut leaves = 0usize;
        let mut inners = 0usize;
        if !self.is_empty() {
            self.check_subtree(self.root, None, &mut leaves, &mut inners, 0)?;
        }
        if leaves != self.len() || (leaves > 0 && inners + 1 != leaves) {
            return Err(CoreError::InvariantViolation);
        }
        let used = leaves + inners + self.free_list_len as usize;
        if used != self.bump_index as usize {
            return Err(CoreError::InvariantViolation);
        }
        let mut prev: Option<u128> = None;
        for (_, leaf) in self.iter(true) {
            if prev.is_some_and(|p| p >= leaf.key_u128()) {
                return Err(CoreError::InvariantViolation);
            }
            prev = Some(leaf.key_u128());
        }
        Ok(())
    }

    fn check_subtree(
        &self,
        idx: u32,
        // (key, len): every key in this subtree shares `len` leading bits
        // with `key`.
        prefix: Option<(u128, u32)>,
        leaves: &mut usize,
        inners: &mut usize,
        depth: usize,
    ) -> CoreResult<()> {
        if depth > 128 || idx as usize >= NODE_CAPACITY {
            return Err(CoreError::InvariantViolation);
        }
        match self.tag(idx) {
            TAG_LEAF => {
                if let Some((k, len)) = prefix {
                    if shared_prefix_len(k, self.leaf_unchecked(idx).key_u128()) < len {
                        return Err(CoreError::InvariantViolation);
                    }
                }
                *leaves += 1;
                Ok(())
            }
            TAG_INNER => {
                let inner = *self.inner(idx);
                if inner.prefix_len >= 128 {
                    return Err(CoreError::InvariantViolation);
                }
                if let Some((k, parent_len)) = prefix {
                    // Prefix lengths strictly increase going down, and the
                    // subtree agrees with the parent's prefix.
                    if inner.prefix_len <= parent_len
                        || shared_prefix_len(k, inner.key.get()) < parent_len
                    {
                        return Err(CoreError::InvariantViolation);
                    }
                }
                *inners += 1;
                for (b, &child) in inner.children.iter().enumerate() {
                    // Every key under children[b] has bit `prefix_len` == b.
                    let child_key = match self.tag(child) {
                        TAG_LEAF => self.leaf_unchecked(child).key_u128(),
                        TAG_INNER => self.inner(child).key.get(),
                        _ => return Err(CoreError::InvariantViolation),
                    };
                    if bit_at(child_key, inner.prefix_len) != b {
                        return Err(CoreError::InvariantViolation);
                    }
                    self.check_subtree(
                        child,
                        Some((inner.key.get(), inner.prefix_len)),
                        leaves,
                        inners,
                        depth + 1,
                    )?;
                }
                Ok(())
            }
            // Uninitialised, free or unknown tags never belong in the tree.
            _ => Err(CoreError::InvariantViolation),
        }
    }
}

/// In-order iterator over a [`CritbitTree`]; allocation free.
pub struct Iter<'a> {
    tree: &'a CritbitTree,
    stack: [u32; ITER_STACK],
    len: usize,
    /// Child visited first: 0 for ascending, 1 for descending.
    first: usize,
}

impl<'a> Iterator for Iter<'a> {
    type Item = (u32, &'a LeafNode);

    fn next(&mut self) -> Option<Self::Item> {
        while self.len > 0 {
            self.len -= 1;
            let idx = self.stack[self.len];
            match self.tree.tag(idx) {
                TAG_LEAF => return Some((idx, self.tree.leaf_unchecked(idx))),
                TAG_INNER => {
                    // Depth is bounded by the key width, so the stack cannot
                    // overflow on a well-formed tree; stop on corruption.
                    if self.len + 2 > ITER_STACK {
                        return None;
                    }
                    let children = self.tree.inner(idx).children;
                    self.stack[self.len] = children[1 - self.first];
                    self.stack[self.len + 1] = children[self.first];
                    self.len += 2;
                }
                _ => return None,
            }
        }
        None
    }
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::BTreeMap;

    fn new_tree() -> Box<CritbitTree> {
        bytemuck::zeroed_box()
    }

    fn leaf(key: u128, qty: u64) -> LeafNode {
        LeafNode::new(key, [7; 32], qty, 0, 0)
    }

    #[test]
    fn empty_tree() {
        let t = new_tree();
        assert!(t.is_empty());
        assert_eq!(t.min_leaf(), None);
        assert_eq!(t.max_leaf(), None);
        assert_eq!(t.iter(true).count(), 0);
        t.check_invariants().unwrap();
    }

    #[test]
    fn insert_find_remove() {
        let mut t = new_tree();
        for k in [5u128, 1, 9, 3, 7, u128::MAX, 0] {
            t.insert(leaf(k, k as u64)).unwrap();
            t.check_invariants().unwrap();
        }
        assert_eq!(t.len(), 7);
        assert_eq!(t.insert(leaf(9, 1)), Err(CoreError::DuplicateOrderId));
        let asc: Vec<u128> = t.iter(true).map(|(_, l)| l.key_u128()).collect();
        assert_eq!(asc, vec![0, 1, 3, 5, 7, 9, u128::MAX]);
        let desc: Vec<u128> = t.iter(false).map(|(_, l)| l.key_u128()).collect();
        assert_eq!(desc, vec![u128::MAX, 9, 7, 5, 3, 1, 0]);
        assert_eq!(t.leaf(t.min_leaf().unwrap()).unwrap().key_u128(), 0);
        assert_eq!(t.leaf(t.max_leaf().unwrap()).unwrap().key_u128(), u128::MAX);
        assert!(t.find(4).is_none());
        assert_eq!(t.remove(4), None);
        assert_eq!(t.remove(5).unwrap().quantity, 5);
        assert!(t.find(5).is_none());
        t.check_invariants().unwrap();
        for k in [0u128, 1, 3, 7, 9, u128::MAX] {
            assert!(t.remove(k).is_some());
            t.check_invariants().unwrap();
        }
        assert!(t.is_empty());
    }

    #[test]
    fn fills_to_capacity_and_reuses_nodes() {
        let mut t = new_tree();
        for k in 0..MAX_ORDERS_PER_SIDE as u128 {
            t.insert(leaf(k * 7919, 1)).unwrap();
        }
        assert!(t.is_full());
        assert_eq!(t.insert(leaf(1, 1)), Err(CoreError::BookFull));
        t.check_invariants().unwrap();
        // Churn: remove and re-insert many times; the pool must not leak.
        for round in 0..5u128 {
            for k in 0..MAX_ORDERS_PER_SIDE as u128 {
                assert!(t.remove(k * 7919 + round).is_some());
                t.insert(leaf(k * 7919 + round + 1, 1)).unwrap();
            }
            t.check_invariants().unwrap();
        }
    }

    #[test]
    fn leaf_mut_updates_in_place() {
        let mut t = new_tree();
        let h = t.insert(leaf(42, 10)).unwrap();
        t.leaf_mut(h).unwrap().quantity = 3;
        assert_eq!(t.leaf(t.find(42).unwrap()).unwrap().quantity, 3);
        assert!(t.leaf(NIL).is_none());
    }

    #[derive(Debug, Clone)]
    enum Op {
        Insert(u128),
        Remove(u128),
    }

    fn key_strategy() -> impl Strategy<Value = u128> {
        prop_oneof![
            0u128..64,
            any::<u128>(),
            (1u64..20, any::<u64>()).prop_map(|(p, s)| (u128::from(p) << 64) | u128::from(s)),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// The tree behaves exactly like a `BTreeMap` reference model.
        #[test]
        fn matches_btreemap_model(ops in prop::collection::vec(
            prop_oneof![
                3 => key_strategy().prop_map(Op::Insert),
                2 => key_strategy().prop_map(Op::Remove),
            ],
            1..400,
        )) {
            let mut t = new_tree();
            let mut model: BTreeMap<u128, u64> = BTreeMap::new();
            for (i, op) in ops.into_iter().enumerate() {
                match op {
                    Op::Insert(k) => {
                        let res = t.insert(leaf(k, i as u64));
                        if model.contains_key(&k) {
                            prop_assert_eq!(res, Err(CoreError::DuplicateOrderId));
                        } else if model.len() >= MAX_ORDERS_PER_SIDE {
                            prop_assert_eq!(res, Err(CoreError::BookFull));
                        } else {
                            prop_assert!(res.is_ok());
                            model.insert(k, i as u64);
                        }
                    }
                    Op::Remove(k) => {
                        let got = t.remove(k).map(|l| l.quantity);
                        prop_assert_eq!(got, model.remove(&k));
                    }
                }
                prop_assert_eq!(t.len(), model.len());
            }
            t.check_invariants().unwrap();
            let got: Vec<(u128, u64)> =
                t.iter(true).map(|(_, l)| (l.key_u128(), l.quantity)).collect();
            let want: Vec<(u128, u64)> = model.iter().map(|(k, v)| (*k, *v)).collect();
            prop_assert_eq!(got, want);
            prop_assert_eq!(
                t.min_leaf().map(|h| t.leaf(h).unwrap().key_u128()),
                model.keys().next().copied()
            );
            prop_assert_eq!(
                t.max_leaf().map(|h| t.leaf(h).unwrap().key_u128()),
                model.keys().next_back().copied()
            );
        }
    }
}
