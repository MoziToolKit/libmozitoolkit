//! Safe zero-copy Python buffer protocol owner and memoryview factory.
//!
//! Exposes `PyBufferOwner` which implements Python's buffer protocol (`__getbuffer__`),
//! ensuring that parent Rust/Python structures or generated buffers remain alive without copying memory.

use pyo3::ffi;
use pyo3::prelude::*;
use pyo3::types::PyMemoryView;
use std::os::raw::{c_int, c_void};

enum BufferStorage {
    Parent { _parent: Py<PyAny> },
    F32 { _data: Vec<f32> },
    I32 { _data: Vec<i32> },
    U32 { _data: Vec<u32> },
}

/// 16-byte aligned static dummy memory for zero-length buffers to prevent null pointer dereferences.
static DUMMY_ALIGNED: [u64; 2] = [0; 2];

/// A lightweight Python buffer protocol adapter that provides a zero-copy view of
/// memory either borrowed from a parent Python object or held in typed Rust vectors.
#[pyclass]
pub struct PyBufferOwner {
    /// Shared with the exporting pyclass: counts live buffer views so mutators can refuse to
    /// reallocate memory a view still points at.
    live_views: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ptr: usize,
    total_bytes: usize,
    itemsize: usize,
    format: &'static [u8], // Null-terminated format string, e.g. b"f\0"
    shape: [ffi::Py_ssize_t; 1],
    strides: [ffi::Py_ssize_t; 1],
    byte_shape: [ffi::Py_ssize_t; 1],
    byte_strides: [ffi::Py_ssize_t; 1],
    readonly: bool,
    _storage: BufferStorage,
}

#[pymethods]
impl PyBufferOwner {
    /// # Safety
    /// Called by CPython's Buffer Protocol with a valid writable `view` pointer (checked non-null
    /// below) while the GIL is held; `self` stays pinned via `Py_NewRef` until `__releasebuffer__`.
    unsafe fn __getbuffer__(
        slf: &Bound<'_, Self>,
        view: *mut ffi::Py_buffer,
        flags: c_int,
    ) -> PyResult<()> {
        if view.is_null() {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "view pointer is null",
            ));
        }
        let this = slf.borrow();
        if (flags & ffi::PyBUF_WRITABLE) != 0 && this.readonly {
            return Err(pyo3::exceptions::PyBufferError::new_err(
                "buffer is read-only",
            ));
        }

        (*view).buf = this.ptr as *mut c_void;
        (*view).obj = ffi::Py_NewRef(slf.as_ptr());
        (*view).len = this.total_bytes as ffi::Py_ssize_t;
        (*view).readonly = if this.readonly { 1 } else { 0 };
        this.live_views
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (*view).ndim = 1;
        (*view).suboffsets = std::ptr::null_mut();
        (*view).internal = std::ptr::null_mut();

        let has_format = (flags & ffi::PyBUF_FORMAT) != 0;
        let itemsize = if has_format { this.itemsize } else { 1 };
        (*view).itemsize = itemsize as ffi::Py_ssize_t;
        (*view).format = if has_format {
            this.format.as_ptr() as *mut std::os::raw::c_char
        } else {
            std::ptr::null_mut()
        };

        if (flags & ffi::PyBUF_ND) != 0 {
            if has_format {
                (*view).shape = this.shape.as_ptr() as *mut ffi::Py_ssize_t;
            } else {
                (*view).shape = this.byte_shape.as_ptr() as *mut ffi::Py_ssize_t;
            }
        } else {
            (*view).shape = std::ptr::null_mut();
        }

        if (flags & ffi::PyBUF_STRIDES) != 0 {
            if has_format {
                (*view).strides = this.strides.as_ptr() as *mut ffi::Py_ssize_t;
            } else {
                (*view).strides = this.byte_strides.as_ptr() as *mut ffi::Py_ssize_t;
            }
        } else {
            (*view).strides = std::ptr::null_mut();
        }

        Ok(())
    }

    /// # Safety
    /// Called by CPython's Buffer Protocol when releasing a previously acquired `Py_buffer`.
    unsafe fn __releasebuffer__(&self, _view: *mut ffi::Py_buffer) {
        self.live_views
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        // Python buffer protocol decrements view->obj automatically.
    }
}

/// Creates a typed zero-copy `PyMemoryView` referencing the slice at `ptr` with `item_count` elements,
/// keeping `parent` alive in memory as long as the memoryview is referenced.
pub fn create_zerocopy_typed_memoryview<'py>(
    py: Python<'py>,
    ptr: *const u8,
    item_count: usize,
    itemsize: usize,
    format: &'static [u8],
    parent: &Bound<'py, PyAny>,
    live_views: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> PyResult<Bound<'py, PyMemoryView>> {
    let total_bytes = item_count * itemsize;
    let safe_ptr = if item_count == 0 || ptr.is_null() {
        DUMMY_ALIGNED.as_ptr() as usize
    } else {
        ptr as usize
    };

    let owner = Bound::new(
        py,
        PyBufferOwner {
            live_views: live_views.clone(),
            ptr: safe_ptr,
            total_bytes,
            itemsize,
            format,
            shape: [item_count as ffi::Py_ssize_t],
            strides: [itemsize as ffi::Py_ssize_t],
            byte_shape: [total_bytes as ffi::Py_ssize_t],
            byte_strides: [1],
            readonly: true,
            _storage: BufferStorage::Parent {
                _parent: parent.clone().unbind(),
            },
        },
    )?;
    // SAFETY: `owner` is a live `PyBufferOwner` implementing `__getbuffer__`; null return is
    // checked and turned into `PyErr` before taking ownership via `from_owned_ptr`.
    unsafe {
        let py_mv_ptr = ffi::PyMemoryView_FromObject(owner.as_ptr());
        if py_mv_ptr.is_null() {
            return Err(PyErr::fetch(py));
        }
        Ok(Bound::from_owned_ptr(py, py_mv_ptr).cast_into::<PyMemoryView>()?)
    }
}

#[inline]
pub fn create_zerocopy_f32_memoryview<'py>(
    py: Python<'py>,
    ptr: *const f32,
    count: usize,
    parent: &Bound<'py, PyAny>,
    live_views: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> PyResult<Bound<'py, PyMemoryView>> {
    create_zerocopy_typed_memoryview(
        py,
        ptr as *const u8,
        count,
        std::mem::size_of::<f32>(),
        b"f\0",
        parent,
        live_views,
    )
}

#[inline]
pub fn create_zerocopy_u32_memoryview<'py>(
    py: Python<'py>,
    ptr: *const u32,
    count: usize,
    parent: &Bound<'py, PyAny>,
    live_views: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> PyResult<Bound<'py, PyMemoryView>> {
    create_zerocopy_typed_memoryview(
        py,
        ptr as *const u8,
        count,
        std::mem::size_of::<u32>(),
        b"I\0",
        parent,
        live_views,
    )
}

#[inline]
pub fn create_zerocopy_i32_memoryview<'py>(
    py: Python<'py>,
    ptr: *const i32,
    count: usize,
    parent: &Bound<'py, PyAny>,
    live_views: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> PyResult<Bound<'py, PyMemoryView>> {
    create_zerocopy_typed_memoryview(
        py,
        ptr as *const u8,
        count,
        std::mem::size_of::<i32>(),
        b"i\0",
        parent,
        live_views,
    )
}

#[inline]
pub fn create_zerocopy_u16_memoryview<'py>(
    py: Python<'py>,
    ptr: *const u16,
    count: usize,
    parent: &Bound<'py, PyAny>,
    live_views: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> PyResult<Bound<'py, PyMemoryView>> {
    create_zerocopy_typed_memoryview(
        py,
        ptr as *const u8,
        count,
        std::mem::size_of::<u16>(),
        b"H\0",
        parent,
        live_views,
    )
}

#[inline]
pub fn create_zerocopy_i16_memoryview<'py>(
    py: Python<'py>,
    ptr: *const i16,
    count: usize,
    parent: &Bound<'py, PyAny>,
    live_views: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> PyResult<Bound<'py, PyMemoryView>> {
    create_zerocopy_typed_memoryview(
        py,
        ptr as *const u8,
        count,
        std::mem::size_of::<i16>(),
        b"h\0",
        parent,
        live_views,
    )
}

#[inline]
pub fn create_zerocopy_i8_memoryview<'py>(
    py: Python<'py>,
    ptr: *const i8,
    count: usize,
    parent: &Bound<'py, PyAny>,
    live_views: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> PyResult<Bound<'py, PyMemoryView>> {
    create_zerocopy_typed_memoryview(
        py,
        ptr as *const u8,
        count,
        std::mem::size_of::<i8>(),
        b"b\0",
        parent,
        live_views,
    )
}

#[inline]
pub fn create_zerocopy_u8_memoryview<'py>(
    py: Python<'py>,
    ptr: *const u8,
    count: usize,
    parent: &Bound<'py, PyAny>,
    live_views: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> PyResult<Bound<'py, PyMemoryView>> {
    create_zerocopy_typed_memoryview(
        py,
        ptr,
        count,
        std::mem::size_of::<u8>(),
        b"B\0",
        parent,
        live_views,
    )
}

/// Creates a memoryview directly over an owned `Vec<f32>` without reallocating or unsafe alignment casting.
pub fn create_owned_f32_memoryview<'py>(
    py: Python<'py>,
    vec: Vec<f32>,
) -> PyResult<Bound<'py, PyMemoryView>> {
    let item_count = vec.len();
    create_owned_typed_memoryview(
        py,
        if item_count == 0 {
            DUMMY_ALIGNED.as_ptr() as usize
        } else {
            vec.as_ptr() as usize
        },
        item_count,
        std::mem::size_of::<f32>(),
        b"f\0",
        BufferStorage::F32 { _data: vec },
    )
}

/// Creates a memoryview directly over an owned `Vec<u32>` without reallocating or unsafe alignment casting.
pub fn create_owned_u32_memoryview<'py>(
    py: Python<'py>,
    vec: Vec<u32>,
) -> PyResult<Bound<'py, PyMemoryView>> {
    let item_count = vec.len();
    create_owned_typed_memoryview(
        py,
        if item_count == 0 {
            DUMMY_ALIGNED.as_ptr() as usize
        } else {
            vec.as_ptr() as usize
        },
        item_count,
        std::mem::size_of::<u32>(),
        b"I\0",
        BufferStorage::U32 { _data: vec },
    )
}

/// Creates a memoryview directly over an owned `Vec<i32>` without reallocating or unsafe alignment casting.
pub fn create_owned_i32_memoryview<'py>(
    py: Python<'py>,
    vec: Vec<i32>,
) -> PyResult<Bound<'py, PyMemoryView>> {
    let item_count = vec.len();
    create_owned_typed_memoryview(
        py,
        if item_count == 0 {
            DUMMY_ALIGNED.as_ptr() as usize
        } else {
            vec.as_ptr() as usize
        },
        item_count,
        std::mem::size_of::<i32>(),
        b"i\0",
        BufferStorage::I32 { _data: vec },
    )
}

fn create_owned_typed_memoryview<'py>(
    py: Python<'py>,
    ptr: usize,
    item_count: usize,
    itemsize: usize,
    format: &'static [u8],
    storage: BufferStorage,
) -> PyResult<Bound<'py, PyMemoryView>> {
    let total_bytes = item_count * itemsize;
    let owner = Bound::new(
        py,
        PyBufferOwner {
            live_views: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            ptr,
            total_bytes,
            itemsize,
            format,
            shape: [item_count as ffi::Py_ssize_t],
            strides: [itemsize as ffi::Py_ssize_t],
            byte_shape: [total_bytes as ffi::Py_ssize_t],
            byte_strides: [1],
            readonly: true,
            _storage: storage,
        },
    )?;
    // SAFETY: `owner` is a live `PyBufferOwner` implementing `__getbuffer__`; null return is
    // checked and turned into `PyErr` before taking ownership via `from_owned_ptr`.
    unsafe {
        let py_mv_ptr = ffi::PyMemoryView_FromObject(owner.as_ptr());
        if py_mv_ptr.is_null() {
            return Err(PyErr::fetch(py));
        }
        Ok(Bound::from_owned_ptr(py, py_mv_ptr).cast_into::<PyMemoryView>()?)
    }
}

#[inline]
fn is_valid_aligned_buf<T>(ptr: *const c_void, count: usize) -> bool {
    count == 0 || (!ptr.is_null() && (ptr as usize).is_multiple_of(std::mem::align_of::<T>()))
}

enum BorrowedInner<T> {
    PyF32(pyo3::buffer::PyBuffer<f32>),
    PyU32(pyo3::buffer::PyBuffer<u32>),
    PyI32(pyo3::buffer::PyBuffer<i32>),
    PyU8(pyo3::buffer::PyBuffer<u8>),
    PyI8(pyo3::buffer::PyBuffer<i8>),
    Owned(Vec<T>),
}

/// Borrowed C-contiguous slice backed either by a validated aligned Python buffer or an owned `Vec<T>`.
///
/// ## Safety invariant
/// Constructors guarantee every borrowed `PyBuffer` variant is C-contiguous, non-null when
/// non-empty, aligned for `T`, and sized as an exact multiple of `size_of::<T>()`.
pub struct BorrowedSlice<T>(BorrowedInner<T>);

impl<T> BorrowedSlice<T> {
    #[inline]
    unsafe fn slice_from_checked_ptr<'a>(ptr: *const c_void, len: usize) -> &'a [T] {
        if len == 0 {
            &[]
        } else {
            // SAFETY: Caller (`BorrowedSlice` constructors) verified `ptr` is non-null, aligned
            // for `T`, and valid for `len` contiguous initialized `T` elements while the `PyBuffer`
            // holds its CPython buffer lock.
            unsafe { std::slice::from_raw_parts(ptr as *const T, len) }
        }
    }

    pub fn as_slice(&self) -> &[T] {
        match &self.0 {
            BorrowedInner::PyF32(b) => {
                // SAFETY: Constructed only via `borrow_f32*` after verifying `T = f32` alignment.
                unsafe { Self::slice_from_checked_ptr(b.buf_ptr(), b.item_count()) }
            }
            BorrowedInner::PyU32(b) => {
                // SAFETY: Constructed only via `borrow_u32`/`borrow_i32` after verifying alignment.
                unsafe { Self::slice_from_checked_ptr(b.buf_ptr(), b.item_count()) }
            }
            BorrowedInner::PyI32(b) => {
                // SAFETY: Constructed only via `borrow_u32`/`borrow_i32` after verifying alignment.
                unsafe { Self::slice_from_checked_ptr(b.buf_ptr(), b.item_count()) }
            }
            BorrowedInner::PyU8(b) => {
                let elem_size = std::mem::size_of::<T>().max(1);
                let len = b.len_bytes() / elem_size;
                // SAFETY: Constructed only via `borrow_u8`/`borrow_f32_or_aligned_bytes` after
                // verifying `T` alignment and byte-length divisibility.
                unsafe { Self::slice_from_checked_ptr(b.buf_ptr(), len) }
            }
            BorrowedInner::PyI8(b) => {
                // SAFETY: Constructed only via `borrow_u8` for 1-byte elements.
                unsafe { Self::slice_from_checked_ptr(b.buf_ptr(), b.item_count()) }
            }
            BorrowedInner::Owned(v) => v.as_slice(),
        }
    }
}

impl<T> std::ops::Deref for BorrowedSlice<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.as_slice()
    }
}

fn try_aligned_u8_f32_buf(obj: &Bound<'_, PyAny>) -> Option<pyo3::buffer::PyBuffer<u8>> {
    let buf = pyo3::buffer::PyBuffer::<u8>::get(obj).ok()?;
    let len_bytes = buf.len_bytes();
    let count = len_bytes / std::mem::size_of::<f32>();
    if buf.is_c_contiguous()
        && len_bytes.is_multiple_of(std::mem::size_of::<f32>())
        && is_valid_aligned_buf::<f32>(buf.buf_ptr(), count)
    {
        Some(buf)
    } else {
        None
    }
}

pub fn borrow_f32(obj: &Bound<'_, PyAny>) -> PyResult<BorrowedSlice<f32>> {
    if let Ok(buf) = pyo3::buffer::PyBuffer::<f32>::get(obj) {
        if buf.is_c_contiguous() && is_valid_aligned_buf::<f32>(buf.buf_ptr(), buf.item_count()) {
            return Ok(BorrowedSlice(BorrowedInner::PyF32(buf)));
        }
    }
    Ok(BorrowedSlice(BorrowedInner::Owned(
        obj.extract::<Vec<f32>>()?,
    )))
}

pub fn borrow_f32_or_aligned_bytes(obj: &Bound<'_, PyAny>) -> PyResult<BorrowedSlice<f32>> {
    if let Ok(buf) = pyo3::buffer::PyBuffer::<f32>::get(obj) {
        if buf.is_c_contiguous() && is_valid_aligned_buf::<f32>(buf.buf_ptr(), buf.item_count()) {
            return Ok(BorrowedSlice(BorrowedInner::PyF32(buf)));
        }
    }
    if let Some(buf) = try_aligned_u8_f32_buf(obj) {
        return Ok(BorrowedSlice(BorrowedInner::PyU8(buf)));
    }
    Ok(BorrowedSlice(BorrowedInner::Owned(
        obj.extract::<Vec<f32>>()?,
    )))
}

pub fn borrow_u32(obj: &Bound<'_, PyAny>) -> PyResult<BorrowedSlice<u32>> {
    if let Ok(buf) = pyo3::buffer::PyBuffer::<u32>::get(obj) {
        if buf.is_c_contiguous() && is_valid_aligned_buf::<u32>(buf.buf_ptr(), buf.item_count()) {
            return Ok(BorrowedSlice(BorrowedInner::PyU32(buf)));
        }
    }
    if let Ok(buf) = pyo3::buffer::PyBuffer::<i32>::get(obj) {
        if buf.is_c_contiguous() && is_valid_aligned_buf::<u32>(buf.buf_ptr(), buf.item_count()) {
            return Ok(BorrowedSlice(BorrowedInner::PyI32(buf)));
        }
    }
    Ok(BorrowedSlice(BorrowedInner::Owned(
        obj.extract::<Vec<u32>>()?,
    )))
}

pub fn borrow_i32(obj: &Bound<'_, PyAny>) -> PyResult<BorrowedSlice<i32>> {
    if let Ok(buf) = pyo3::buffer::PyBuffer::<i32>::get(obj) {
        if buf.is_c_contiguous() && is_valid_aligned_buf::<i32>(buf.buf_ptr(), buf.item_count()) {
            return Ok(BorrowedSlice(BorrowedInner::PyI32(buf)));
        }
    }
    if let Ok(buf) = pyo3::buffer::PyBuffer::<u32>::get(obj) {
        if buf.is_c_contiguous() && is_valid_aligned_buf::<i32>(buf.buf_ptr(), buf.item_count()) {
            return Ok(BorrowedSlice(BorrowedInner::PyU32(buf)));
        }
    }
    Ok(BorrowedSlice(BorrowedInner::Owned(
        obj.extract::<Vec<i32>>()?,
    )))
}

pub fn borrow_u8(obj: &Bound<'_, PyAny>) -> PyResult<BorrowedSlice<u8>> {
    if let Ok(buf) = pyo3::buffer::PyBuffer::<u8>::get(obj) {
        if buf.is_c_contiguous() && is_valid_aligned_buf::<u8>(buf.buf_ptr(), buf.item_count()) {
            return Ok(BorrowedSlice(BorrowedInner::PyU8(buf)));
        }
    }
    if let Ok(buf) = pyo3::buffer::PyBuffer::<i8>::get(obj) {
        if buf.is_c_contiguous() && is_valid_aligned_buf::<u8>(buf.buf_ptr(), buf.item_count()) {
            return Ok(BorrowedSlice(BorrowedInner::PyI8(buf)));
        }
    }
    Ok(BorrowedSlice(BorrowedInner::Owned(
        obj.extract::<Vec<u8>>()?,
    )))
}

/// Calls `f` with a mutable `&mut [f32]` view over a writable `f32` or aligned `u8` Python buffer.
/// Returns `Ok(None)` if `obj` is not a writable aligned C-contiguous buffer.
pub fn try_with_mut_f32_buffer<R>(
    obj: &Bound<'_, PyAny>,
    reject_readonly: bool,
    f: impl FnOnce(&mut [f32]) -> PyResult<R>,
) -> PyResult<Option<R>> {
    if let Ok(buf) = pyo3::buffer::PyBuffer::<f32>::get(obj) {
        if buf.readonly() {
            if reject_readonly {
                return Err(pyo3::exceptions::PyBufferError::new_err(
                    "buffer must be writable",
                ));
            }
        } else if buf.is_c_contiguous()
            && is_valid_aligned_buf::<f32>(buf.buf_ptr(), buf.item_count())
        {
            let count = buf.item_count();
            let slice: &mut [f32] = if count == 0 {
                &mut []
            } else {
                // SAFETY: `buf` is writable, C-contiguous, non-null, 4-byte aligned, and holds
                // the CPython buffer lock for the duration of `f`.
                unsafe { std::slice::from_raw_parts_mut(buf.buf_ptr() as *mut f32, count) }
            };
            return Ok(Some(f(slice)?));
        }
    }
    if let Some(buf) = try_aligned_u8_f32_buf(obj) {
        if buf.readonly() {
            if reject_readonly {
                return Err(pyo3::exceptions::PyBufferError::new_err(
                    "buffer must be writable",
                ));
            }
        } else {
            let count = buf.len_bytes() / std::mem::size_of::<f32>();
            let slice: &mut [f32] = if count == 0 {
                &mut []
            } else {
                // SAFETY: `try_aligned_u8_f32_buf` verified C-contiguity, 4-byte alignment,
                // non-null pointer, and byte-length divisibility; `buf` is writable and locked.
                unsafe { std::slice::from_raw_parts_mut(buf.buf_ptr() as *mut f32, count) }
            };
            return Ok(Some(f(slice)?));
        }
    }
    Ok(None)
}
