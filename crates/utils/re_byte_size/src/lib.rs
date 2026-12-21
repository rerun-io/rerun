//! Calculate the heap-allocated size of values at runtime.
//!
//! ## Feature flags
#![doc = document_features::document_features!()]
//!

mod arrow_sizes;
mod bookkeeping_btreemap;
#[cfg(feature = "egui")]
mod egui_sizes;
#[cfg(feature = "emath")]
mod emath_sizes;
mod mem_usage_tree;
mod parking_lot_sizes;
mod primitive_sizes;
mod smallvec_sizes;
mod std_sizes;
mod tuple_sizes;
#[cfg(feature = "url")]
mod url_sizes;

pub mod testing;

pub use self::bookkeeping_btreemap::BookkeepingBTreeMap;
pub use self::mem_usage_tree::{
    MemUsageNode, MemUsageTree, MemUsageTreeCapture, NamedMemUsageTree,
};

/// Derive macro for the `SizeBytes` trait.
pub use re_byte_size_derive::SizeBytes;

// ---

/// Approximations of stack and heap size for both internal and external types.
///
/// Mostly used for statistics and triggering events such as garbage collection.
pub trait SizeBytes {
    const IS_POD: bool = false;

    /// Returns the total size of `self` in bytes, accounting for both stack and heap space.
    #[inline]
    fn total_size_bytes(&self) -> u64 {
        self.stack_size_bytes() + self.heap_size_bytes()
    }

    /// Returns the total size of `self` on the stack, in bytes.
    ///
    /// Defaults to `std::mem::size_of_val(self)`.
    #[inline]
    fn stack_size_bytes(&self) -> u64 {
        std::mem::size_of_val(self) as _
    }

    /// Returns how many bytes `self` uses on the heap.
    ///
    /// In some cases `self` may be just a slice of a larger buffer.
    /// This will in that case only return the memory used by that smaller slice.
    ///
    /// If we however are the sole owner of the memory (e.g. a `Vec`), then we return
    /// the heap size of all children plus the capacity of the buffer.
    fn heap_size_bytes(&self) -> u64;
}
