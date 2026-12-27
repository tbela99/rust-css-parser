//! Interior mutable column of the arena.
//!
//! The arena follows the shared mutable model of the typescript implementation: the columns are read and written
//! through `&self` (visitors written in javascript re-enter the arena while a transformation runs). The columns of an
//! arena are ranges of a single zeroed allocation (a [`Block`]): one allocation and one free per arena instead of one per
//! column, and one copy pass when the arena grows. A column is a pointer and a length in the block of its arena.
//! Soundness: no reference into the block ever escapes these methods (values are copied in and out), the arena is
//! `!Sync` (single threaded), and a block replaced by a growth is freed only when no javascript view can read it (see
//! `Arena::resize`).

use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::cell::Cell;
use std::ptr::NonNull;

/// a zeroed allocation that holds the columns of an arena
pub struct Block {
    ptr: NonNull<u8>,
    layout: Layout,
}

/// the alignment of the columns in a block: the 8 bytes values (`f64`, `u64`) are aligned
pub const BLOCK_ALIGN: usize = 16;

impl Block {
    /// a zeroed block of `bytes` bytes: the pages that are not written are not resident
    pub fn zeroed(bytes: usize) -> Self {
        let layout = Layout::from_size_align(bytes.max(BLOCK_ALIGN), BLOCK_ALIGN).expect("arena block layout");
        // SAFETY: the layout has a non zero size
        let ptr = unsafe { alloc_zeroed(layout) };
        let Some(ptr) = NonNull::new(ptr) else {
            std::alloc::handle_alloc_error(layout);
        };
        Self { ptr, layout }
    }

    /// a block that holds nothing: the placeholder of a block taken from its arena (see `Arena::drop`)
    pub const fn dangling() -> Self {
        // SAFETY: a zero size layout with a valid alignment. a dangling block is never read nor freed
        Self { ptr: NonNull::dangling(), layout: unsafe { Layout::from_size_align_unchecked(0, BLOCK_ALIGN) } }
    }

    #[inline(always)]
    /// address of the block
    pub fn as_ptr(&self) -> *mut u8 {
        self.ptr.as_ptr()
    }

    /// size in bytes
    pub fn size(&self) -> usize {
        self.layout.size()
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // a dangling block is not allocated (see `Block::dangling`), the other blocks have a non zero size
        if self.layout.size() != 0 {
            // SAFETY: allocated with this layout
            unsafe { dealloc(self.ptr.as_ptr(), self.layout) }
        }
    }
}

/// a column of an arena: the values of a field, by node id
pub struct Column<T: Copy + Default> {
    ptr: Cell<*mut T>,
    len: Cell<usize>,
}

impl<T: Copy + Default> Column<T> {
    /// an unbound column, see [`Column::bind`]
    pub const fn unbound() -> Self {
        Self { ptr: Cell::new(std::ptr::null_mut()), len: Cell::new(0) }
    }

    /// point the column to `len` elements at `ptr`, in the block of its arena
    ///
    /// # Safety
    /// `ptr` is aligned for `T`, valid for `len` elements and outlives the column or its next `bind`
    #[inline]
    pub unsafe fn bind(&self, ptr: *mut u8, len: usize) {
        self.ptr.set(ptr as *mut T);
        self.len.set(len);
    }

    /// value of a slot (`column[id]`). out of range reads return the default value (`undefined` -> 0)
    #[inline(always)]
    pub fn get(&self, id: u32) -> T {
        let id = id as usize;
        if id < self.len.get() {
            // SAFETY: in bounds of the bound range
            unsafe { *self.ptr.get().add(id) }
        } else {
            T::default()
        }
    }

    /// write a slot (`column[id] = value`). out of range writes are ignored, like typed arrays
    #[inline(always)]
    pub fn set(&self, id: u32, value: T) {
        let id = id as usize;
        if id < self.len.get() {
            // SAFETY: in bounds of the bound range
            unsafe { *self.ptr.get().add(id) = value }
        }
    }

    #[inline(always)]
    /// number of values
    pub fn len(&self) -> usize {
        self.len.get()
    }

    #[inline(always)]
    /// true if the column has no value
    pub fn is_empty(&self) -> bool {
        self.len.get() == 0
    }

    /// the values
    #[inline]
    pub fn as_slice(&self) -> &[T] {
        if self.len.get() == 0 {
            return &[];
        }
        // SAFETY: see the module documentation, the slice is not kept across a growth
        unsafe { std::slice::from_raw_parts(self.ptr.get(), self.len.get()) }
    }

    /// copy of the data
    pub fn to_vec(&self) -> Vec<T> {
        self.as_slice().to_vec()
    }

    /// pointer to the data, for the javascript typed array views. valid until the next growth
    pub fn as_ptr(&self) -> *const T {
        self.ptr.get()
    }

    /// mutable pointer to the data, for the javascript typed array views
    pub fn as_mut_ptr(&self) -> *mut T {
        self.ptr.get()
    }
}
