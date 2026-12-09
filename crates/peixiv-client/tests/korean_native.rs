#![cfg(target_pointer_width = "64")]

use std::mem::{offset_of, size_of};

use peixiv_client::{ko, native};

const _: fn(&ko::native::RaptureAtkModule) -> *mut ko::native::UiModule =
    |module| module.ui_module_ptr;
const _: fn(&ko::native::RaptureAtkModule) -> &native::Utf8String = |module| &module.italic_on;

#[test]
fn korean_offsets_are_visible_through_the_embedded_types() {
    use ko::native::{AtkModule, RaptureAtkModule, TextService, UiModule};

    assert_eq!(size_of::<TextService>(), 0x20);
    assert_eq!(size_of::<AtkModule>(), 0x82e0);
    assert_eq!(size_of::<RaptureAtkModule>(), 0x2a970);
    assert_eq!(size_of::<UiModule>(), 0xffb90);
    assert_eq!(
        offset_of!(UiModule, rapture_atk_module.atk_module.current_ui_scene),
        0xda930
    );
    assert_eq!(offset_of!(RaptureAtkModule, agent_update_flag), 0x886f);
    assert_eq!(offset_of!(RaptureAtkModule, ui_module_ptr), 0x12418);
    assert_eq!(offset_of!(RaptureAtkModule, italic_on), 0x8688);
    assert_eq!(offset_of!(UiModule, addon_sheet_name), 0xfecc8);
    assert_eq!(offset_of!(AtkModule, is_hud_initialized), 0x82d1);

    let layout = ko::layouts::get_struct("Client::UI::RaptureAtkModule")
        .expect("Korean RaptureAtkModule layout");
    assert_eq!(layout.native_type, Some("RaptureAtkModule"));
}

#[test]
fn korean_metadata_uses_the_same_hud_offset_as_the_native_type() {
    let layout =
        ko::layouts::get_struct("Component::GUI::AtkModule").expect("Korean AtkModule layout");
    let field = layout
        .fields
        .iter()
        .find(|field| field.name == "IsHudInitialized")
        .expect("verified HUD field");
    assert_eq!(
        field.offset as usize,
        offset_of!(ko::native::AtkModule, is_hud_initialized)
    );
    for layout in ko::layouts::OVERRIDES {
        let size = layout.size.expect("size of audited layout");
        assert!(layout.fields.iter().all(|field| field.offset < size));
    }
}

#[test]
fn korean_module_reexports_shared_native_types() {
    let variant: ko::native::ExcelVariant = native::ExcelVariant::MULTI_ROW;
    assert_eq!(variant.0, 1);
}
