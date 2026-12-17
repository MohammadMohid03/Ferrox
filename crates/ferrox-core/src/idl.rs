//! Anchor IDL descriptions of the zero-copy layouts (feature `idl-build`).
//!
//! The program embeds these types in its zero-copy accounts, so Anchor's IDL
//! generator needs a description of each one. They are written by hand
//! because this crate deliberately does not depend on `anchor-lang`. Every
//! description mirrors the `#[repr(C)]` struct field for field, padding
//! included, so a client decoding the IDL reads the same bytes the program
//! writes. `layout_matches_struct_sizes` keeps the two from drifting apart.
//!
//! Tagged unions (`AnyNode`, `AnyEvent`) are exposed as their raw words;
//! the tag says how to read them (see [`crate::critbit`] and
//! [`crate::events`]).

use std::collections::BTreeMap;

use anchor_lang_idl::build::IdlBuild;
use anchor_lang_idl::types::{
    IdlArrayLen, IdlDefinedFields, IdlField, IdlRepr, IdlReprModifier, IdlSerialization, IdlType,
    IdlTypeDef, IdlTypeDefTy,
};

use crate::critbit::{AnyNode, CritbitTree, NODE_CAPACITY};
use crate::events::{AnyEvent, EventQueue, EVENT_QUEUE_CAPACITY};
use crate::open_orders::{OpenOrdersState, OrderSlot, MAX_OPEN_ORDERS};
use crate::units::PodU128;

fn field(name: &str, ty: IdlType) -> IdlField {
    IdlField {
        name: name.into(),
        docs: Vec::new(),
        ty,
    }
}

fn array(ty: IdlType, len: usize) -> IdlType {
    IdlType::Array(Box::new(ty), IdlArrayLen::Value(len))
}

fn defined<T: IdlBuild>() -> IdlType {
    IdlType::Defined {
        name: T::get_full_path(),
        generics: Vec::new(),
    }
}

/// Inserts `T` and everything it references, as Anchor's derive does.
fn insert<T: IdlBuild>(types: &mut BTreeMap<String, IdlTypeDef>) {
    if let Some(ty) = T::create_type() {
        types.insert(T::get_full_path(), ty);
        T::insert_types(types);
    }
}

fn bytemuck_struct(name: &str, docs: &str, fields: Vec<IdlField>) -> IdlTypeDef {
    IdlTypeDef {
        name: name.into(),
        docs: vec![docs.into()],
        serialization: IdlSerialization::Bytemuck,
        repr: Some(IdlRepr::C(IdlReprModifier {
            packed: false,
            align: None,
        })),
        generics: Vec::new(),
        ty: IdlTypeDefTy::Struct {
            fields: Some(IdlDefinedFields::Named(fields)),
        },
    }
}

macro_rules! idl_type {
    ($ty:ident, $docs:literal, [$($f:expr),* $(,)?] $(, inserts [$($dep:ty),*])?) => {
        impl IdlBuild for $ty {
            fn create_type() -> Option<IdlTypeDef> {
                Some(bytemuck_struct(stringify!($ty), $docs, vec![$($f),*]))
            }

            #[allow(unused_variables)]
            fn insert_types(types: &mut BTreeMap<String, IdlTypeDef>) {
                $($(insert::<$dep>(types);)*)?
            }

            fn get_full_path() -> String {
                format!("{}::{}", module_path!(), stringify!($ty))
            }
        }
    };
}

idl_type!(
    PodU128,
    "u128 as two little-endian u64 words (low word first), 8-byte aligned.",
    [field("words", array(IdlType::U64, 2))]
);

idl_type!(
    AnyNode,
    "Critbit node. tag: 0 unused, 1 inner, 2 leaf, 3 free; data is tag-specific.",
    [
        field("tag", IdlType::U32),
        field("pad", IdlType::U32),
        field("data", array(IdlType::U64, 9)),
    ]
);

idl_type!(
    CritbitTree,
    "Critbit tree of resting orders keyed by order id.",
    [
        field("root", IdlType::U32),
        field("leaf_count", IdlType::U32),
        field("free_list_head", IdlType::U32),
        field("free_list_len", IdlType::U32),
        field("bump_index", IdlType::U32),
        field("pad", IdlType::U32),
        field("nodes", array(defined::<AnyNode>(), NODE_CAPACITY)),
    ],
    inserts[AnyNode]
);

idl_type!(
    AnyEvent,
    "Queue event. kind: 1 fill, 2 out; data is kind-specific.",
    [
        field("kind", IdlType::U8),
        field("pad", array(IdlType::U8, 7)),
        field("data", array(IdlType::U64, 17)),
    ]
);

idl_type!(
    EventQueue,
    "Ring buffer of events awaiting the crank.",
    [
        field("head", IdlType::U32),
        field("count", IdlType::U32),
        field("seq_num", IdlType::U64),
        field("events", array(defined::<AnyEvent>(), EVENT_QUEUE_CAPACITY)),
    ],
    inserts[AnyEvent]
);

idl_type!(
    OrderSlot,
    "One resting order owned by an open-orders account.",
    [
        field("order_id", defined::<PodU128>()),
        field("client_order_id", IdlType::U64),
        field("side", IdlType::U8),
        field("is_used", IdlType::U8),
        field("pad", array(IdlType::U8, 6)),
    ],
    inserts[PodU128]
);

idl_type!(
    OpenOrdersState,
    "A trader's free/locked balances and resting orders.",
    [
        field("base_free", IdlType::U64),
        field("base_locked", IdlType::U64),
        field("quote_free", IdlType::U64),
        field("quote_locked", IdlType::U64),
        field("slots", array(defined::<OrderSlot>(), MAX_OPEN_ORDERS)),
    ],
    inserts[OrderSlot]
);

#[cfg(test)]
mod tests {
    use super::*;

    /// Byte size of an IDL type, following `repr(C)` alignment rules.
    fn size_align(ty: &IdlType, types: &BTreeMap<String, IdlTypeDef>) -> (usize, usize) {
        match ty {
            IdlType::U8 => (1, 1),
            IdlType::U32 => (4, 4),
            IdlType::U64 => (8, 8),
            IdlType::Array(inner, IdlArrayLen::Value(n)) => {
                let (s, a) = size_align(inner, types);
                (s * n, a)
            }
            IdlType::Defined { name, .. } => {
                let def = &types[name];
                let IdlTypeDefTy::Struct {
                    fields: Some(IdlDefinedFields::Named(fields)),
                } = &def.ty
                else {
                    panic!("unexpected type def {name}");
                };
                let (mut size, mut align) = (0, 1);
                for f in fields {
                    let (s, a) = size_align(&f.ty, types);
                    assert_eq!(size % a, 0, "{name}.{} would need implicit padding", f.name);
                    size += s;
                    align = align.max(a);
                }
                assert_eq!(size % align, 0, "{name} would need tail padding");
                (size, align)
            }
            other => panic!("unexpected IDL type {other:?}"),
        }
    }

    fn idl_size<T: IdlBuild>() -> usize {
        let mut types = BTreeMap::new();
        insert::<T>(&mut types);
        size_align(&defined::<T>(), &types).0
    }

    #[test]
    fn layout_matches_struct_sizes() {
        use core::mem::size_of;
        assert_eq!(idl_size::<PodU128>(), size_of::<PodU128>());
        assert_eq!(idl_size::<AnyNode>(), size_of::<AnyNode>());
        assert_eq!(idl_size::<CritbitTree>(), size_of::<CritbitTree>());
        assert_eq!(idl_size::<AnyEvent>(), size_of::<AnyEvent>());
        assert_eq!(idl_size::<EventQueue>(), size_of::<EventQueue>());
        assert_eq!(idl_size::<OrderSlot>(), size_of::<OrderSlot>());
        assert_eq!(idl_size::<OpenOrdersState>(), size_of::<OpenOrdersState>());
    }
}
