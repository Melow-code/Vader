use super::*;
use crate::abi::object::slot;

#[test]
fn the_device_has_the_layout_the_title_tests_before_it_calls() {
    let device = device();
    // Byte 0x18 not zero: calls come to the table.
    assert_eq!(crate::memory::title::peek(device as u64 + 0x18, false), Some(1));
    assert_eq!(slot::<extern "system" fn(This) -> u32>(device, 0x38)(device), 1);
    let mut same = std::ptr::null();
    let query = slot::<extern "system" fn(This, *const Iid, *mut This) -> Hresult>(device, 0);
    for wanted in std::iter::once(&iid::DEVICE).chain(&iid::DEVICE_LEVELS) {
        assert_eq!(query(device, wanted, &mut same), S_OK);
        assert_eq!(same, device);
    }
    assert_eq!(query(device, &iid::RESOURCE, &mut same), E_NOINTERFACE);
    assert!(same.is_null());
}

#[test]
fn a_device_method_nothing_is_written_for_fails_and_is_named() {
    let device = device();
    // CreateReservedResource (0xf0).
    let missing = slot::<extern "system" fn(This, usize, usize, usize) -> Hresult>(device, 0xf0);
    assert_eq!(missing(device, 0x7ff0_0000_0000, 0, 3), E_NOTIMPL);
    assert!(census::unsupported_calls(census::Kind::Device, 30) >= 1);
    assert_eq!(census::name(census::Kind::Device, 30), "CreateReservedResource");
}

#[test]
fn feature_queries_describe_the_console() {
    let device = device();
    let check = slot::<extern "system" fn(This, u32, *mut u8, u32) -> Hresult>(device, 0x68);
    let levels = [0xb000u32, 0xc100, 0xd000];
    let mut query = FeatureLevels { count: 3, requested: levels.as_ptr() as u64, ..FeatureLevels::default() };
    assert_eq!(check(device, 2, (&raw mut query).cast(), 24), S_OK);
    assert_eq!(query.highest, 0xc100);
    assert_eq!(check(device, 2, (&raw mut query).cast(), 16), E_INVALIDARG);
    let mut options = [0u32; 16];
    assert_eq!(check(device, 0, options.as_mut_ptr().cast(), 64), S_OK);
    assert_eq!(options[9], 40, "GPU address bits");
    let mut samples = [28u32, 4, 0, 0];
    assert_eq!(check(device, 4, samples.as_mut_ptr().cast(), 16), S_OK);
    assert_eq!(samples[3], 1);
    assert_eq!(check(device, 77, options.as_mut_ptr().cast(), 64), E_NOTIMPL);
}

#[test]
fn graphics_addresses_are_all_of_user_space() {
    let mut config = VirtualMemory { page_table_pages: 4, ..VirtualMemory::default() };
    assert_eq!(configure_virtual_memory(&mut config), S_OK);
    assert!(0 < config.lowest && config.lowest < config.highest);
    assert_eq!(configure_virtual_memory(std::ptr::null_mut()), E_INVALIDARG);
}
