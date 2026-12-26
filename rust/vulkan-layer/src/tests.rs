//! Unit tests for the Vulkan virtual HDR layer negotiation, proc dispatch, and format injection.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// `VK_STRUCTURE_TYPE_IMAGE_COMPRESSION_PROPERTIES_EXT` as `vulkan_core.h` has it, not the layer's
/// own constant.
const VK_IMAGE_COMPRESSION_PROPERTIES: u32 = 1_000_338_004;

#[repr(C)]
struct FakeDispatchable {
    dispatch_table: usize,
}

static NEXT_DISPATCH: AtomicUsize = AtomicUsize::new(0x10_000);
static PHYSICAL_DISPATCH: AtomicUsize = AtomicUsize::new(0x20_000);
static STATE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn state_test_lock() -> std::sync::MutexGuard<'static, ()> {
    STATE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Each name leads to its function.
///
/// # Safety
/// `handle` is null, unknown to the layer or a live mock.
#[track_caller]
unsafe fn assert_resolves(lookup: Gipa, handle: Handle, routes: &[(&CStr, *const ())]) {
    for (name, expected) in routes {
        // SAFETY: the caller vouches for `handle`; `name` is NUL-terminated.
        let found = unsafe { lookup(handle, name.as_ptr()) };
        assert_eq!(found.map(|f| f as *const ()), Some(*expected), "{name:?}");
    }
}

/// Each name leads nowhere.
///
/// # Safety
/// As for [`assert_resolves`].
#[track_caller]
unsafe fn assert_refuses(lookup: Gipa, handle: Handle, names: &[&CStr]) {
    for name in names {
        // SAFETY: the caller vouches for `handle`; `name` is NUL-terminated.
        let found = unsafe { lookup(handle, name.as_ptr()) };
        assert!(found.is_none(), "{name:?} must not resolve");
    }
}

/// Gives `create` the info a loader passes, of the kinds (info, chain) and with `link` as the next
/// layer.
fn with_info<L>(kinds: (u32, u32), mut link: L, create: impl FnOnce(&CreateInfo) -> i32) {
    let chain = Chain {
        kind: kinds.1,
        next: ptr::null(),
        function: 0,
        link: &mut link,
    };
    let info = CreateInfo {
        kind: kinds.0,
        next: (&raw const chain).cast(),
        flags: 0,
        app: ptr::null(),
        layers: 0,
        layer_names: ptr::null(),
        extensions: 0,
        extension_names: ptr::null(),
    };
    assert_eq!(create(&info), SUCCESS);
}

fn with_instance_info(
    gipa: Gipa,
    physical_gipa: Function,
    create: impl FnOnce(&CreateInfo) -> i32,
) {
    let link = Link {
        next: ptr::null_mut(),
        gipa,
        physical_gipa,
    };
    with_info((1, 47), link, create);
}

/// An instance created through the layer's vkCreateInstance hook; [`free`] it after `destroy`.
fn new_instance(gipa: Gipa, physical_gipa: Function) -> Handle {
    let mut instance: Handle = ptr::null_mut();
    // SAFETY: the info and its layer link are valid; `instance` receives an owned mock.
    with_instance_info(gipa, physical_gipa, |info| unsafe {
        create(info, ptr::null(), &mut instance)
    });
    assert!(!instance.is_null());
    instance
}

/// # Safety
/// `mock` came from a fake create function and is not used again.
unsafe fn free(mock: Handle) {
    // SAFETY: the fake create functions box every handle they return.
    drop(unsafe { Box::from_raw(mock.cast::<FakeDispatchable>()) });
}

fn fn_ptr(f: *const ()) -> Function {
    // SAFETY: test helpers expose valid `unsafe extern "system" fn()` pointers.
    Some(unsafe { std::mem::transmute::<*const (), unsafe extern "system" fn()>(f) })
}

unsafe extern "system" fn fake_dummy_proc() {}
unsafe extern "system" fn fake_physical_feature_proc() {}
unsafe extern "system" fn fake_instance_fallback_proc() {}
unsafe extern "system" fn fake_device_fallback_proc() {}
unsafe extern "system" fn fake_destroy_instance(_handle: Handle, _alloc: *const c_void) {}
unsafe extern "system" fn fake_destroy_device(_handle: Handle, _alloc: *const c_void) {}
unsafe extern "system" fn fake_create_surface(
    _handle: Handle,
    _info: *const Win32Surface,
    _alloc: *const c_void,
    out: *mut u64,
) -> i32 {
    // SAFETY: test passes a valid pointer when non-null.
    unsafe {
        if !out.is_null() {
            *out = 0x5555;
        }
    }
    SUCCESS
}
unsafe extern "system" fn fake_destroy_surface(
    _handle: Handle,
    _surface: u64,
    _alloc: *const c_void,
) {
}
unsafe extern "system" fn fake_formats(
    _dev: Handle,
    _surface: u64,
    count: *mut u32,
    _out: *mut Format,
) -> i32 {
    // SAFETY: test passes a valid `count` pointer.
    unsafe {
        *count = 0;
    }
    SUCCESS
}
unsafe extern "system" fn fake_formats2(
    _dev: Handle,
    _info: *const SurfaceInfo,
    count: *mut u32,
    _out: *mut Format2,
) -> i32 {
    // SAFETY: test passes a valid `count` pointer.
    unsafe {
        *count = 0;
    }
    SUCCESS
}

unsafe extern "system" fn fake_create_instance(
    _info: *const CreateInfo,
    _alloc: *const c_void,
    out: *mut Handle,
) -> i32 {
    let inst = Box::new(FakeDispatchable {
        dispatch_table: NEXT_DISPATCH.fetch_add(16, Ordering::Relaxed),
    });
    // SAFETY: test passes a valid `out` handle pointer.
    unsafe {
        *out = Box::into_raw(inst).cast();
    }
    SUCCESS
}

unsafe extern "system" fn fake_create_device(
    _phys: Handle,
    _info: *const c_void,
    _alloc: *const c_void,
    out: *mut Handle,
) -> i32 {
    let dev = Box::new(FakeDispatchable {
        dispatch_table: NEXT_DISPATCH.fetch_add(16, Ordering::Relaxed),
    });
    // SAFETY: test passes a valid `out` handle pointer.
    unsafe {
        *out = Box::into_raw(dev).cast();
    }
    SUCCESS
}

unsafe extern "system" fn fake_next_gipa(_handle: Handle, name: *const c_char) -> Function {
    if name.is_null() {
        return None;
    }
    // SAFETY: callers pass NUL-terminated C literals.
    let bytes = unsafe { CStr::from_ptr(name).to_bytes() };
    match bytes {
        b"vkCreateInstance" => fn_ptr(fake_create_instance as *const ()),
        b"vkDestroyInstance" => fn_ptr(fake_destroy_instance as *const ()),
        b"vkCreateDevice" => fn_ptr(fake_create_device as *const ()),
        b"vkCreateWin32SurfaceKHR" => fn_ptr(fake_create_surface as *const ()),
        b"vkDestroySurfaceKHR" => fn_ptr(fake_destroy_surface as *const ()),
        b"vkGetPhysicalDeviceSurfaceFormatsKHR" => fn_ptr(fake_formats as *const ()),
        b"vkGetPhysicalDeviceSurfaceFormats2KHR" => fn_ptr(fake_formats2 as *const ()),
        b"vkGetPhysicalDeviceProperties" | b"vkCreateSwapchainKHR" | b"vkInstanceOnlyCmd" => {
            fn_ptr(fake_instance_fallback_proc as *const ())
        }
        _ => None,
    }
}

unsafe extern "system" fn fake_next_physical_gipa(
    _handle: Handle,
    name: *const c_char,
) -> Function {
    if name.is_null() {
        return None;
    }
    // SAFETY: callers pass NUL-terminated C literals.
    let bytes = unsafe { CStr::from_ptr(name).to_bytes() };
    match bytes {
        b"vkGetPhysicalDeviceFeatures" => fn_ptr(fake_physical_feature_proc as *const ()),
        b"vkEnumeratePhysicalDeviceGroups" => fn_ptr(fake_dummy_proc as *const ()),
        _ => None,
    }
}

unsafe extern "system" fn fake_next_gdpa(_handle: Handle, name: *const c_char) -> Function {
    if name.is_null() {
        return None;
    }
    // SAFETY: callers pass NUL-terminated C literals.
    let bytes = unsafe { CStr::from_ptr(name).to_bytes() };
    match bytes {
        b"vkDestroyDevice" => fn_ptr(fake_destroy_device as *const ()),
        b"vkQueuePresentKHR" => fn_ptr(fake_device_fallback_proc as *const ()),
        _ => None,
    }
}

#[test]
fn formats_are_not_duplicated_and_short_buffers_are_bounded() {
    let sdr = Format {
        format: 44,
        color_space: 0,
    };
    let mut values = vec![sdr];
    extend(&mut values);
    extend(&mut values);
    assert_eq!(values.len(), 3);
    let mut buffer = [Format::default(); 2];
    let mut count = 1;
    assert_eq!(
        // SAFETY: `count` is a local and the closure indexes a two-entry buffer.
        unsafe { copy_formats(&values, &mut count, |i, format| buffer[i] = format) },
        INCOMPLETE
    );
    assert_eq!(count, 1);
    assert_eq!(buffer[0], sdr);
    assert_eq!(buffer[1], Format::default());
}

#[test]
fn negotiation_validates_inputs_and_sets_distinct_physical_proc_addr() {
    assert_eq!(
        // SAFETY: passing null exercises the null check in vkNegotiateLoaderLayerInterfaceVersion.
        unsafe { vkNegotiateLoaderLayerInterfaceVersion(ptr::null_mut()) },
        FAILED
    );
    let mut bad_kind = Negotiation {
        kind: 2,
        next: ptr::null_mut(),
        version: 2,
        gipa: None,
        gdpa: None,
        physical_gipa: None,
    };
    assert_eq!(
        // SAFETY: `bad_kind` is a live Negotiation struct.
        unsafe { vkNegotiateLoaderLayerInterfaceVersion(&mut bad_kind) },
        FAILED
    );

    let mut bad_ver = Negotiation {
        kind: 1,
        next: ptr::null_mut(),
        version: 0,
        gipa: None,
        gdpa: None,
        physical_gipa: None,
    };
    assert_eq!(
        // SAFETY: `bad_ver` is a live Negotiation struct.
        unsafe { vkNegotiateLoaderLayerInterfaceVersion(&mut bad_ver) },
        FAILED
    );

    // SAFETY: dummy function pointer retyped for test sentinel verification.
    let sentinel = unsafe {
        std::mem::transmute::<Function, Option<Gipa>>(fn_ptr(fake_dummy_proc as *const ()))
    };
    let expected_gipa: Option<Gipa> = Some(vkGetInstanceProcAddr);
    let expected_gdpa: Option<Gipa> = Some(vkGetDeviceProcAddr);
    let expected_physical: Option<Gipa> = Some(vkGetPhysicalDeviceProcAddr);
    let mut v1 = Negotiation {
        kind: 1,
        next: ptr::null_mut(),
        version: 1,
        gipa: None,
        gdpa: None,
        physical_gipa: sentinel,
    };
    assert_eq!(
        // SAFETY: `v1` is a live Negotiation struct with version 1.
        unsafe { vkNegotiateLoaderLayerInterfaceVersion(&mut v1) },
        SUCCESS
    );
    assert_eq!(v1.version, 1);
    assert_eq!(
        v1.gipa.map(|f| f as usize),
        expected_gipa.map(|f| f as usize)
    );
    assert_eq!(
        v1.gdpa.map(|f| f as usize),
        expected_gdpa.map(|f| f as usize)
    );
    assert_eq!(
        v1.physical_gipa.map(|f| f as usize),
        sentinel.map(|f| f as usize),
        "v1 negotiation must leave physical_gipa untouched"
    );

    let mut v2 = Negotiation {
        kind: 1,
        next: ptr::null_mut(),
        version: 4,
        gipa: None,
        gdpa: None,
        physical_gipa: None,
    };
    assert_eq!(
        // SAFETY: `v2` is a live Negotiation struct with version >= 2.
        unsafe { vkNegotiateLoaderLayerInterfaceVersion(&mut v2) },
        SUCCESS
    );
    assert_eq!(v2.version, 2);
    assert_eq!(
        v2.gipa.map(|f| f as usize),
        expected_gipa.map(|f| f as usize)
    );
    assert_eq!(
        v2.gdpa.map(|f| f as usize),
        expected_gdpa.map(|f| f as usize)
    );
    assert_eq!(
        v2.physical_gipa.map(|f| f as usize),
        expected_physical.map(|f| f as usize)
    );
    assert_ne!(
        v2.physical_gipa.map(|p| p as usize),
        v2.gipa.map(|p| p as usize),
        "physical_gipa must not be aliased to vkGetInstanceProcAddr"
    );
}

#[test]
fn gipa_gdpa_and_physical_gipa_route_commands_correctly() {
    let _state_lock = state_test_lock();
    // SAFETY: testing proc-addr exports with null instance/device handles and valid C literals.
    unsafe {
        assert!(vkGetInstanceProcAddr(ptr::null_mut(), ptr::null()).is_none());
        assert!(vkGetPhysicalDeviceProcAddr(ptr::null_mut(), ptr::null()).is_none());
        assert!(vkGetDeviceProcAddr(ptr::null_mut(), ptr::null()).is_none());
        assert_resolves(
            vkGetInstanceProcAddr,
            ptr::null_mut(),
            &[
                (c"vkGetInstanceProcAddr", vkGetInstanceProcAddr as *const ()),
                (c"vkCreateInstance", create as *const ()),
                (
                    c"vk_layerGetPhysicalDeviceProcAddr",
                    vkGetPhysicalDeviceProcAddr as *const (),
                ),
                (c"vkCreateDevice", create_device as *const ()),
            ],
        );
        assert_refuses(
            vkGetInstanceProcAddr,
            ptr::null_mut(),
            &[c"vkUnknownGlobal"],
        );
        assert_refuses(
            vkGetInstanceProcAddr,
            ptr::null_mut(),
            &[
                c"vkGetDeviceProcAddr",
                c"vkDestroyInstance",
                c"vkCreateWin32SurfaceKHR",
                c"vkDestroySurfaceKHR",
                c"vkGetPhysicalDeviceSurfaceFormatsKHR",
                c"vkGetPhysicalDeviceSurfaceFormats2KHR",
            ],
        );
        assert_refuses(
            vkGetPhysicalDeviceProcAddr,
            ptr::null_mut(),
            &[
                c"vkGetPhysicalDeviceSurfaceFormatsKHR",
                c"vkGetPhysicalDeviceSurfaceFormats2KHR",
            ],
        );
        assert_refuses(
            vkGetDeviceProcAddr,
            ptr::null_mut(),
            &[c"vkGetDeviceProcAddr", c"vkDestroyDevice"],
        );
    }

    // Create a fake instance through the layer's vkCreateInstance hook.
    let inst = new_instance(fake_next_gipa, fn_ptr(fake_next_physical_gipa as *const ()));

    // Physical-device GIPA returns our physical-device hooks and next layer's physical-device
    // commands, NEVER global/instance/device commands via vkGetInstanceProcAddr.
    // SAFETY: `inst` is live until destroyed below and every command name is a valid C string literal.
    unsafe {
        assert_resolves(
            vkGetPhysicalDeviceProcAddr,
            inst,
            &[
                (
                    c"vkGetPhysicalDeviceSurfaceFormatsKHR",
                    formats as *const (),
                ),
                (
                    c"vkGetPhysicalDeviceSurfaceFormats2KHR",
                    formats2 as *const (),
                ),
                (
                    c"vkGetPhysicalDeviceFeatures",
                    fake_physical_feature_proc as *const (),
                ),
            ],
        );
        assert_refuses(
            vkGetPhysicalDeviceProcAddr,
            inst,
            &[
                c"vkCreateInstance",
                c"vkDestroyInstance",
                c"vkCreateDevice",
                c"vkGetDeviceProcAddr",
                c"vkGetInstanceProcAddr",
                c"vkCreateWin32SurfaceKHR",
                c"vkDestroySurfaceKHR",
                c"vkInstanceOnlyCmd",
                c"vkCreateSwapchainKHR",
            ],
        );

        // GIPA exposes bootstrap commands and enabled hooks on valid instances,
        // and forwards unknown instance commands through `d.next`.
        assert_resolves(
            vkGetInstanceProcAddr,
            inst,
            &[
                (c"vkCreateInstance", create as *const ()),
                (c"vkGetInstanceProcAddr", vkGetInstanceProcAddr as *const ()),
                (
                    c"vk_layerGetPhysicalDeviceProcAddr",
                    vkGetPhysicalDeviceProcAddr as *const (),
                ),
                (c"vkCreateWin32SurfaceKHR", create_surface as *const ()),
                (c"vkDestroySurfaceKHR", destroy_surface as *const ()),
                (
                    c"vkGetPhysicalDeviceSurfaceFormatsKHR",
                    formats as *const (),
                ),
                (
                    c"vkGetPhysicalDeviceSurfaceFormats2KHR",
                    formats2 as *const (),
                ),
                (
                    c"vkInstanceOnlyCmd",
                    fake_instance_fallback_proc as *const (),
                ),
            ],
        );
    }

    // Create a fake physical device sharing the instance's dispatch key and a VkDevice.
    let mut phys = FakeDispatchable {
        // SAFETY: `inst` points to our FakeDispatchable created above.
        dispatch_table: unsafe { *inst.cast::<usize>() },
    };
    let mut dev: Handle = ptr::null_mut();
    let link = DeviceLink {
        next: ptr::null_mut(),
        gipa: fake_next_gipa,
        gdpa: fake_next_gdpa,
    };
    // SAFETY: `phys` shares `inst`'s dispatch key and the info carries a valid DeviceChain.
    with_info((3, 48), link, |info| unsafe {
        create_device(
            (&raw mut phys).cast(),
            (&raw const *info).cast(),
            ptr::null(),
            &mut dev,
        )
    });
    assert!(!dev.is_null());

    // SAFETY: `dev` and `inst` are owned mock dispatchable handles created above and cleaned up here.
    unsafe {
        assert_resolves(
            vkGetDeviceProcAddr,
            dev,
            &[
                (c"vkGetDeviceProcAddr", vkGetDeviceProcAddr as *const ()),
                (c"vkDestroyDevice", destroy_device as *const ()),
                (c"vkQueuePresentKHR", fake_device_fallback_proc as *const ()),
            ],
        );
        assert_refuses(vkGetDeviceProcAddr, dev, &[c"vkUnknownDeviceCmd"]);

        // Tear down device and instance cleanly, verifying lookups return None afterward.
        destroy_device(dev, ptr::null());
        assert_refuses(vkGetDeviceProcAddr, dev, &[c"vkDestroyDevice"]);
        free(dev);
        assert!(
            key(inst).is_some(),
            "instance key remains valid until vkDestroyInstance"
        );
        destroy(inst, ptr::null());
        assert_refuses(
            vkGetInstanceProcAddr,
            inst,
            &[
                c"vkDestroyInstance",
                c"vkGetPhysicalDeviceSurfaceFormats2KHR",
            ],
        );
        assert_refuses(
            vkGetPhysicalDeviceProcAddr,
            inst,
            &[c"vkGetPhysicalDeviceSurfaceFormats2KHR"],
        );
        free(inst);
    }
    let _ = PHYSICAL_DISPATCH.load(Ordering::Relaxed);
}

#[test]
fn proc_addr_gates_extensions_on_instance_support_and_rejects_unknown_handles() {
    let _state_lock = state_test_lock();

    let unknown = FakeDispatchable {
        dispatch_table: 0xBAD0_0001,
    };
    let unknown_handle = (&raw const unknown).cast_mut().cast();
    // SAFETY: `unknown_handle` points to a valid FakeDispatchable not registered in `state()`.
    unsafe {
        // The Khronos Vulkan loader queries `vkCreateInstance` with a non-null,
        // not-yet-registered `*created_instance` pointer (`loader/loader.c`),
        // so bootstrap entry points must resolve even before `create()` runs (#292).
        assert_resolves(
            vkGetInstanceProcAddr,
            unknown_handle,
            &[
                (c"vkCreateInstance", create as *const ()),
                (c"vkGetInstanceProcAddr", vkGetInstanceProcAddr as *const ()),
                (
                    c"vk_layerGetPhysicalDeviceProcAddr",
                    vkGetPhysicalDeviceProcAddr as *const (),
                ),
            ],
        );
        assert_refuses(
            vkGetInstanceProcAddr,
            unknown_handle,
            &[
                c"vkCreateDevice",
                c"vkGetDeviceProcAddr",
                c"vkDestroyInstance",
                c"vkCreateWin32SurfaceKHR",
                c"vkDestroySurfaceKHR",
                c"vkGetPhysicalDeviceSurfaceFormatsKHR",
                c"vkGetPhysicalDeviceSurfaceFormats2KHR",
            ],
        );
        assert_refuses(
            vkGetPhysicalDeviceProcAddr,
            unknown_handle,
            &[c"vkGetPhysicalDeviceSurfaceFormats2KHR"],
        );
    }

    // Instance 1: core only (no surface or formats2 extensions enabled).
    unsafe extern "system" fn core_only_gipa(_handle: Handle, name: *const c_char) -> Function {
        if name.is_null() {
            return None;
        }
        // SAFETY: callers pass NUL-terminated C literals.
        match unsafe { CStr::from_ptr(name).to_bytes() } {
            b"vkCreateInstance" => fn_ptr(fake_create_instance as *const ()),
            b"vkDestroyInstance" => fn_ptr(fake_destroy_instance as *const ()),
            b"vkCreateDevice" => fn_ptr(fake_create_device as *const ()),
            _ => None,
        }
    }
    let inst1 = new_instance(core_only_gipa, fn_ptr(fake_next_physical_gipa as *const ()));
    // SAFETY: `inst1` is a live mock until it is freed below.
    unsafe {
        assert!(vkGetInstanceProcAddr(inst1, c"vkCreateDevice".as_ptr()).is_some());
        assert!(vkGetInstanceProcAddr(inst1, c"vkGetDeviceProcAddr".as_ptr()).is_some());
        assert!(vkGetInstanceProcAddr(inst1, c"vkDestroyInstance".as_ptr()).is_some());
        assert_refuses(
            vkGetInstanceProcAddr,
            inst1,
            &[
                c"vkCreateWin32SurfaceKHR",
                c"vkDestroySurfaceKHR",
                c"vkGetPhysicalDeviceSurfaceFormatsKHR",
                c"vkGetPhysicalDeviceSurfaceFormats2KHR",
            ],
        );
        assert_refuses(
            vkGetPhysicalDeviceProcAddr,
            inst1,
            &[
                c"vkGetPhysicalDeviceSurfaceFormatsKHR",
                c"vkGetPhysicalDeviceSurfaceFormats2KHR",
            ],
        );
        assert_resolves(
            vkGetPhysicalDeviceProcAddr,
            inst1,
            &[(
                c"vkGetPhysicalDeviceFeatures",
                fake_physical_feature_proc as *const (),
            )],
        );
        destroy(inst1, ptr::null());
        free(inst1);
    }

    // Instance 2: KHR_surface + KHR_win32_surface enabled, KHR_get_surface_capabilities2 NOT enabled.
    unsafe extern "system" fn surface_v1_only_gipa(
        _handle: Handle,
        name: *const c_char,
    ) -> Function {
        if name.is_null() {
            return None;
        }
        // SAFETY: callers pass NUL-terminated C literals.
        match unsafe { CStr::from_ptr(name).to_bytes() } {
            b"vkCreateInstance" => fn_ptr(fake_create_instance as *const ()),
            b"vkDestroyInstance" => fn_ptr(fake_destroy_instance as *const ()),
            b"vkCreateWin32SurfaceKHR" => fn_ptr(fake_create_surface as *const ()),
            b"vkDestroySurfaceKHR" => fn_ptr(fake_destroy_surface as *const ()),
            b"vkGetPhysicalDeviceSurfaceFormatsKHR" => fn_ptr(fake_formats as *const ()),
            _ => None,
        }
    }
    let inst2 = new_instance(
        surface_v1_only_gipa,
        fn_ptr(fake_next_physical_gipa as *const ()),
    );
    // SAFETY: `inst2` is a live mock until it is freed below.
    unsafe {
        let phys2 = FakeDispatchable {
            dispatch_table: *inst2.cast::<usize>(),
        };
        let phys2_handle = (&raw const phys2).cast_mut().cast();

        assert_resolves(
            vkGetInstanceProcAddr,
            inst2,
            &[
                (c"vkCreateWin32SurfaceKHR", create_surface as *const ()),
                (c"vkDestroySurfaceKHR", destroy_surface as *const ()),
                (
                    c"vkGetPhysicalDeviceSurfaceFormatsKHR",
                    formats as *const (),
                ),
            ],
        );
        assert_resolves(
            vkGetPhysicalDeviceProcAddr,
            phys2_handle,
            &[(
                c"vkGetPhysicalDeviceSurfaceFormatsKHR",
                formats as *const (),
            )],
        );
        assert_refuses(
            vkGetInstanceProcAddr,
            inst2,
            &[c"vkGetPhysicalDeviceSurfaceFormats2KHR"],
        );
        assert_refuses(
            vkGetPhysicalDeviceProcAddr,
            phys2_handle,
            &[c"vkGetPhysicalDeviceSurfaceFormats2KHR"],
        );

        destroy(inst2, ptr::null());
        free(inst2);
    }
}

#[test]
fn formats2_preserves_caller_pnext_and_fills_known_injected_structs() {
    let _state_lock = state_test_lock();
    unsafe extern "system" fn fake_sdr_formats2(
        _dev: Handle,
        _info: *const SurfaceInfo,
        count: *mut u32,
        out: *mut Format2,
    ) -> i32 {
        let sdr = Format {
            format: 44,
            color_space: 0,
        };
        // SAFETY: caller passes valid `count` and optionally an `out` buffer of `*count` slots.
        unsafe {
            if out.is_null() {
                *count = 1;
                return SUCCESS;
            }
            let cap = *count as usize;
            let n = cap.min(1);
            if n == 1 {
                (*out).format = sdr;
                if !(*out).next.is_null() {
                    let hdr = &mut *((*out).next as *mut VulkanHeader);
                    if hdr.kind == VK_IMAGE_COMPRESSION_PROPERTIES {
                        let props = &mut *((*out).next as *mut ImageCompressionProperties);
                        props.flags = 0x11;
                        props.fixed_rate_flags = 0x22;
                    }
                }
            }
            *count = n as u32;
            if cap == 0 { INCOMPLETE } else { SUCCESS }
        }
    }

    unsafe extern "system" fn fake_sdr_gipa(_handle: Handle, name: *const c_char) -> Function {
        if name.is_null() {
            return None;
        }
        // SAFETY: callers pass NUL-terminated C literals.
        match unsafe { CStr::from_ptr(name).to_bytes() } {
            b"vkCreateInstance" => fn_ptr(fake_create_instance as *const ()),
            b"vkDestroyInstance" => fn_ptr(fake_destroy_instance as *const ()),
            b"vkGetPhysicalDeviceSurfaceFormats2KHR" => fn_ptr(fake_sdr_formats2 as *const ()),
            _ => None,
        }
    }

    let inst = new_instance(fake_sdr_gipa, None);
    // SAFETY: `inst` is a live mock until it is freed below.
    unsafe {
        let key_val = key(inst).unwrap();
        let fake_surface = 0xDEAD_BEEF_u64;
        state()
            .lock()
            .unwrap()
            .surfaces
            .insert(fake_surface, (key_val, usize::MAX));

        let s_info = SurfaceInfo {
            kind: 1000119001,
            next: ptr::null(),
            surface: fake_surface,
        };
        let mut pnext = [
            ImageCompressionProperties {
                kind: VK_IMAGE_COMPRESSION_PROPERTIES,
                next: ptr::null_mut(),
                flags: 0xDEAD_BEEF,
                fixed_rate_flags: 0xDEAD_BEEF,
            },
            ImageCompressionProperties {
                kind: VK_IMAGE_COMPRESSION_PROPERTIES,
                next: ptr::null_mut(),
                flags: 0xDEAD_BEEF,
                fixed_rate_flags: 0xDEAD_BEEF,
            },
            ImageCompressionProperties {
                kind: VK_IMAGE_COMPRESSION_PROPERTIES,
                next: ptr::null_mut(),
                flags: 0xDEAD_BEEF,
                fixed_rate_flags: 0xDEAD_BEEF,
            },
        ];
        let mut out = [
            Format2 {
                kind: 1000119002,
                next: (&raw mut pnext[0]).cast(),
                format: Format::default(),
            },
            Format2 {
                kind: 1000119002,
                next: (&raw mut pnext[1]).cast(),
                format: Format::default(),
            },
            Format2 {
                kind: 1000119002,
                next: (&raw mut pnext[2]).cast(),
                format: Format::default(),
            },
        ];
        // Without a stream the formats are the driver's own, with what it says about each.
        state().lock().unwrap().inject = InjectCache::streaming_hdr(usize::MAX, false);
        let mut count = 3u32;
        assert_eq!(
            formats2(inst, &s_info, &mut count, out.as_mut_ptr()),
            SUCCESS
        );
        assert_eq!(count, 1);
        assert_eq!((pnext[0].flags, pnext[0].fixed_rate_flags), (0x11, 0x22));
        assert_eq!(pnext[1].flags, 0xDEAD_BEEF);

        // With one the two HDR formats follow, and the layer answers for them.
        state().lock().unwrap().inject = InjectCache::streaming_hdr(usize::MAX, true);
        let mut count = 3u32;
        assert_eq!(
            formats2(inst, &s_info, &mut count, out.as_mut_ptr()),
            SUCCESS
        );
        assert_eq!(count, 3);
        assert_eq!((pnext[0].flags, pnext[0].fixed_rate_flags), (0x11, 0x22));
        for (index, format) in [(1, 97), (2, 64)] {
            assert_eq!(out[index].format.format, format);
            assert_eq!(
                (pnext[index].flags, pnext[index].fixed_rate_flags),
                (0, 0),
                "format {format} reports what was in memory"
            );
            assert_eq!(pnext[index].kind, VK_IMAGE_COMPRESSION_PROPERTIES);
        }

        state().lock().unwrap().inject = InjectCache::default();
        state().lock().unwrap().surfaces.remove(&fake_surface);
        destroy(inst, ptr::null());
        free(inst);
    }
}

#[test]
fn inject_cache_reuses_window_and_stream_probes_within_ttl_and_expires() {
    let _state_lock = state_test_lock();
    let stream_probes = AtomicUsize::new(0);
    let hdr_probes = AtomicUsize::new(0);
    let surface_a = 0xAA01u64;
    let surface_b = 0xAA02u64;
    let win_a = 0x1111usize;
    let win_b = 0x2222usize;
    {
        let mut s = state().lock().unwrap();
        s.surfaces.insert(surface_a, (0xF001, win_a));
        s.surfaces.insert(surface_b, (0xF001, win_b));
        s.inject = InjectCache::default();
    }

    let probe_stream = || {
        stream_probes.fetch_add(1, Ordering::Relaxed);
        true
    };
    let probe_hdr = |window: usize| {
        hdr_probes.fetch_add(1, Ordering::Relaxed);
        window == win_a
    };

    let t0 = Instant::now();
    assert!(inject_with(surface_a, t0, probe_stream, probe_hdr));
    assert!(inject_with(
        surface_a,
        t0 + Duration::from_millis(50),
        probe_stream,
        probe_hdr
    ));
    assert_eq!(stream_probes.load(Ordering::Relaxed), 1);
    assert_eq!(hdr_probes.load(Ordering::Relaxed), 1);

    assert!(!inject_with(
        surface_b,
        t0 + Duration::from_millis(100),
        probe_stream,
        probe_hdr
    ));
    assert_eq!(stream_probes.load(Ordering::Relaxed), 1);
    assert_eq!(hdr_probes.load(Ordering::Relaxed), 2);

    assert!(inject_with(
        surface_a,
        t0 + INJECT_CACHE_TTL + Duration::from_millis(1),
        probe_stream,
        probe_hdr
    ));
    assert_eq!(stream_probes.load(Ordering::Relaxed), 2);
    assert_eq!(hdr_probes.load(Ordering::Relaxed), 3);

    let mut s = state().lock().unwrap();
    s.surfaces.remove(&surface_a);
    s.surfaces.remove(&surface_b);
    s.inject = InjectCache::default();
}

#[test]
fn loader_bootstrap_queries_create_instance_with_unregistered_non_null_handle() {
    let _state_lock = state_test_lock();
    // Khronos Vulkan-Loader (`loader_create_instance_chain`) allocates the
    // loader_instance before calling into the layer chain and passes that
    // non-null, not-yet-registered pointer into `next_gipa(*created_instance, "vkCreateInstance")`.
    let loader_stub = FakeDispatchable {
        dispatch_table: 0xDEAD_10AD,
    };
    let pre_created: Handle = (&raw const loader_stub).cast_mut().cast();
    // SAFETY: `pre_created` points to a live FakeDispatchable, `info` holds valid layer chain
    // links, and the returned `vkCreateInstance` entry point matches `Create`.
    unsafe {
        let create_fn = vkGetInstanceProcAddr(pre_created, c"vkCreateInstance".as_ptr())
            .expect("vkGetInstanceProcAddr must resolve vkCreateInstance for loader pre-created handles (#292)");
        let create_fn: Create = std::mem::transmute(create_fn);
        let mut inst: Handle = pre_created;
        with_instance_info(
            fake_next_gipa,
            fn_ptr(fake_next_physical_gipa as *const ()),
            |info| create_fn(info, ptr::null(), &mut inst),
        );
        assert_ne!(inst, pre_created);
        assert!(vkGetInstanceProcAddr(inst, c"vkDestroyInstance".as_ptr()).is_some());
        destroy(inst, ptr::null());
        free(inst);
    }
}

#[test]
fn manifest_declares_vulkan_1_4_api_version() {
    let manifest = include_str!("../VkLayer_butterpollo_hdr.json");
    assert!(
        manifest.contains("\"api_version\": \"1.4.0\""),
        "layer manifest should advertise Vulkan 1.4.0 to avoid loader version warnings"
    );
}

#[test]
fn fill_known_pnext_walks_chain_and_zeros_image_compression_properties() {
    let mut props = ImageCompressionProperties {
        kind: VK_IMAGE_COMPRESSION_PROPERTIES,
        next: ptr::null_mut(),
        flags: 0xDEAD_BEEF,
        fixed_rate_flags: 0x1234,
    };
    let mut head = VulkanHeader {
        kind: 999,
        next: (&raw mut props).cast(),
    };
    // SAFETY: `head` and `props` are live aligned structs forming a valid pNext chain.
    unsafe { fill_known_pnext((&raw mut head).cast()) };
    assert_eq!(props.flags, 0);
    assert_eq!(props.fixed_rate_flags, 0);
}
