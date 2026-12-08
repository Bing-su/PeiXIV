use peixiv_codegen::layout::LayoutCatalog;
use rstest::rstest;

// Selected entries from aers/FFXIVClientStructs at 296b9cb04ada288d4b4fc0f0376bc04695d22e3c.
const LAYOUT_YAML: &str = r"
enums: []
structs:
- type: Component::GUI::AtkResNode
  name: AtkResNode
  namespace: Component.GUI
  union: False
  size: 192
  fields:
  - type: unsigned int
    name: NodeId
    offset: 8
  - type: Component::GUI::AtkResNode*
    name: ParentNode
    offset: 32
- type: Animation::Animation::hkaAnimationBinding::DefaultStruct
  name: DefaultStruct
  fields:
  - type: int
    name: DefaultOffsets
    offset: 0
    size: 6
    is_string: False
  member_functions: []
";

#[rstest]
#[case("NodeId", Some(("unsigned int", 8)))]
#[case("ParentNode", Some(("Component::GUI::AtkResNode*", 32)))]
#[case("Missing", None)]
fn finds_declared_fields(#[case] name: &str, #[case] expected: Option<(&str, u32)>) {
    let catalog = LayoutCatalog::from_yaml(LAYOUT_YAML.as_bytes()).expect("valid layout fixture");
    let layout = catalog.structs().first().unwrap();

    assert_eq!(layout.r#type, "Component::GUI::AtkResNode");
    assert_eq!(layout.size, Some(192));
    assert_eq!(
        layout
            .fields
            .iter()
            .find(|field| field.name == name)
            .map(|field| (field.r#type.as_str(), field.offset)),
        expected
    );
}

#[test]
fn reads_types_without_a_declared_size() {
    let catalog = LayoutCatalog::from_yaml(LAYOUT_YAML.as_bytes()).expect("valid layout fixture");
    let layout = catalog
        .structs()
        .iter()
        .find(|layout| layout.r#type == "Animation::Animation::hkaAnimationBinding::DefaultStruct")
        .unwrap();

    assert_eq!(layout.size, None);
}

#[test]
fn rejects_a_document_without_structures() {
    let error = LayoutCatalog::from_yaml("enums: []".as_bytes()).unwrap_err();

    assert!(error.to_string().contains("structs"));
}

const INTEROP_YAML: &str = r"
enums:
- type: Example::Flags
  name: Flags
  namespace: Example
  underlying: unsigned __int64
  flags: True
  values: {None: 0, Largest: 18446744073709551615}
- type: Example::State
  name: State
  namespace: Example
  underlying: int
  flags: False
  values: {Unknown: -1}
structs:
- type: Example::Object
  name: Object
  namespace: Example
  union: True
  size: 32
  fields:
  - {type: Example::Base, name: Base, offset: 0, base: true}
  - {type: char, name: Label, offset: 8, size: 12, is_string: True}
  - type: unsigned int
    name: Mask
    offset: 8
    bits:
    - {type: bool, name: Enabled, offset: 3, size: 1}
    - {type: byte, name: UnkBits4, offset: 4, size: -2}
  - type: __fastcall
    name: Callback
    offset: 8
    return_type: void
    parameters:
    - {type: int, name: value}
  vtable_size: 16
  virtual_functions:
  - {name: Unknown, offset: 0}
  - {name: Known, offset: 8, return_type: bool, parameters: []}
  member_functions:
  - {name: Update, signature: E8 ?? ??, return_type: void, parameters: []}
  static_member_functions:
  - {name: Count, signature: 8B C1, return_type: int, parameters: []}
  static_members:
  - name: Instance
    signature: 48 8B 05 ?? ?? ?? ??
    relative_follow_offsets: [3]
    is_pointer: True
    return_type: Example::Object
";

#[test]
fn preserves_signed_and_unsigned_enum_values() {
    let catalog =
        LayoutCatalog::from_yaml(INTEROP_YAML.as_bytes()).expect("valid exporter metadata");
    let [flags, state] = catalog.enums() else {
        panic!("expected the two fixture enums");
    };
    assert_eq!(flags.r#type, "Example::Flags");
    assert!(flags.flags);
    assert_eq!(flags.underlying, "unsigned __int64");
    assert_eq!(flags.values.get("Largest"), Some(&i128::from(u64::MAX)));
    assert_eq!(state.r#type, "Example::State");
    assert_eq!(state.values.get("Unknown"), Some(&-1));
}

#[test]
fn preserves_field_layout_metadata() {
    let catalog =
        LayoutCatalog::from_yaml(INTEROP_YAML.as_bytes()).expect("valid exporter metadata");
    assert_eq!(catalog.structs().len(), 1);
    let object = catalog.structs().first().unwrap();
    assert_eq!(object.r#type, "Example::Object");
    assert_eq!(object.namespace.as_deref(), Some("Example"));
    assert!(object.r#union);
    let [base, label, mask, callback] = object.fields.as_slice() else {
        panic!("expected the four fixture fields");
    };
    assert_eq!(base.name, "Base");
    assert!(base.base);
    assert_eq!(label.name, "Label");
    assert_eq!(label.size, Some(12));
    assert!(label.is_string);
    assert_eq!(mask.name, "Mask");
    let bits = &mask.bits;
    let bit = &bits[0];
    assert_eq!((bit.name.as_str(), bit.offset, bit.size), ("Enabled", 3, 1));
    assert_eq!(bits[1].size, -2);
    assert_eq!(callback.name, "Callback");
    assert_eq!(callback.return_type.as_deref(), Some("void"));
    let parameters = callback.parameters.as_ref().unwrap();
    assert_eq!(parameters.first().unwrap().name, "value");
}

#[test]
fn preserves_virtual_member_and_static_declarations() {
    let catalog =
        LayoutCatalog::from_yaml(INTEROP_YAML.as_bytes()).expect("valid exporter metadata");
    let object = catalog.structs().first().unwrap();

    assert_eq!(object.vtable_size, Some(16));
    let virtual_functions = object.virtual_functions.as_deref().unwrap();
    assert!(virtual_functions[0].parameters.is_none());
    assert_eq!(virtual_functions[1].offset, 8);
    assert!(virtual_functions[1].parameters.as_ref().unwrap().is_empty());
    assert_eq!(object.member_functions[0].signature, "E8 ?? ??");
    assert_eq!(object.static_member_functions[0].return_type, "int");
    let instance = object.static_members.first().unwrap();
    assert_eq!(instance.relative_follow_offsets, [3]);
    assert!(instance.is_pointer);
}

// Reduced cases from the same upstream export as LAYOUT_YAML.
const UPSTREAM_REVIEW_CASES_YAML: &str = r"
structs:
- type: Client::Game::Control::TimelineTransitController
  name: TimelineTransitController
  fields: []
  virtual_functions: []
- type: Animation::Animation::hkaAnimation::DataChunk
  name: DataChunk
  fields: []
- type: Client::Game::Character::TimelineContainer
  name: TimelineContainer
  fields:
  - {type: __int64, name: BannerTimelineSheet, offset: 776}
  - {type: 'Component::Exd::Sheets::BannerTimeline', name: BannerTimelineSheet, offset: 816}
";

#[test]
fn distinguishes_unknown_vtable_entries_from_no_virtual_functions() {
    let catalog = LayoutCatalog::from_yaml(UPSTREAM_REVIEW_CASES_YAML.as_bytes()).unwrap();
    let controller = catalog
        .structs()
        .iter()
        .find(|layout| layout.r#type == "Client::Game::Control::TimelineTransitController")
        .unwrap();
    let data_chunk = catalog
        .structs()
        .iter()
        .find(|layout| layout.r#type == "Animation::Animation::hkaAnimation::DataChunk")
        .unwrap();

    assert_eq!(controller.vtable_size, None);
    assert!(controller.virtual_functions.as_ref().unwrap().is_empty());
    assert!(data_chunk.virtual_functions.is_none());
}

#[test]
fn preserves_fields_with_duplicate_exported_names() {
    let catalog = LayoutCatalog::from_yaml(UPSTREAM_REVIEW_CASES_YAML.as_bytes()).unwrap();
    let container = catalog
        .structs()
        .iter()
        .find(|layout| layout.r#type == "Client::Game::Character::TimelineContainer")
        .unwrap();

    let offsets: Vec<_> = container
        .fields
        .iter()
        .filter(|field| field.name == "BannerTimelineSheet")
        .map(|field| field.offset)
        .collect();
    assert_eq!(offsets, [776, 816]);
}
