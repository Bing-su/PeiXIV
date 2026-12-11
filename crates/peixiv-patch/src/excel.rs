use std::{error::Error, ops::Range};

use hao::Module;
use hao::dotnet::entries::{Entry, MemberRefParent, Method};
use hao::dotnet::il::{HandlerKind, Instruction, Label, MemberToken, MethodBody, OpCode, Operand};
use hao::dotnet::signature::TypeSig;

const KOREAN_EXCEL_LANGUAGE: i32 = 7; // Lumina.Data.Language.Korean in the audited release.

// Sheet-name locals audited against the 15.0.4.2 DLL pinned in compatibility.json.
const LOOKUP_TABLE_LOCAL: usize = 3;
const SLICED_LOOKUP_TABLE_LOCAL: usize = 6;

pub(crate) fn apply(module: &Module) -> Result<(), Box<dyn Error>> {
    set_korean_excel_language(module)?;
    for lookup in lookup_methods(module)? {
        let mut method = lookup.method.get_mut();
        let Method { name, body, .. } = &mut *method;
        let body = body.as_mut().ok_or("missing Excel lookup IL")?;
        let arguments = lookup_arguments(body, name, &lookup)?;
        let local = u16::try_from(body.locals.len())?;
        let replacement = default_language(lookup.language_width, local);
        for range in arguments.ranges {
            let original = body
                .instructions
                .get_mut(range)
                .ok_or("missing Excel language argument")?;
            if !explicit_language(original, &arguments.language, &body.locals) {
                return Err(format!("unexpected Excel language argument in {name}").into());
            }
            original.clone_from_slice(&replacement);
        }
        body.locals.push(arguments.language);
    }
    Ok(())
}

pub(crate) fn verify(module: &Module) -> Result<(), Box<dyn Error>> {
    verify_korean_excel_language(module)?;
    for lookup in lookup_methods(module)? {
        let method = lookup.method.get();
        let body = method.body.as_ref().ok_or("missing Excel lookup IL")?;
        let arguments = lookup_arguments(body, &method.name, &lookup)?;
        let local = body
            .locals
            .len()
            .checked_sub(1)
            .ok_or("missing language local")?;
        let load_local = u16::try_from(local)?;
        let expected = default_language(lookup.language_width, load_local);
        if body.locals.get(local) != Some(&arguments.language)
            || arguments
                .ranges
                .into_iter()
                .any(|range| body.instructions.get(range) != Some(expected.as_slice()))
        {
            return Err(format!(
                "Excel lookup in {} does not use the default language",
                method.name
            )
            .into());
        }
    }
    Ok(())
}

fn set_korean_excel_language(module: &Module) -> Result<(), &'static str> {
    let (constructor, assignment) = default_language_assignment(module)?;
    let mut constructor = constructor.get_mut();
    let body = constructor
        .body
        .as_mut()
        .ok_or("missing DataManager constructor IL")?;
    let original = body
        .instructions
        .get_mut(assignment)
        .ok_or("missing DataManager Excel language assignment")?;
    let [receiver, getter, conversion] = original else {
        return Err("unexpected DataManager Excel language assignment");
    };
    if *receiver != Instruction::ldarg(0)
        || !references(
            getter,
            OpCode::Call,
            "Dalamud.Data.DataManager::get_Language",
        )
        || !references(
            conversion,
            OpCode::Call,
            "Dalamud.Utility.ClientLanguageExtensions::ToLumina",
        )
    {
        return Err("unexpected original DataManager Excel language assignment");
    }

    original.clone_from_slice(&korean_language_assignment());
    Ok(())
}

fn verify_korean_excel_language(module: &Module) -> Result<(), &'static str> {
    let (constructor, assignment) = default_language_assignment(module)?;
    let constructor = constructor.get();
    let body = constructor
        .body
        .as_ref()
        .ok_or("missing DataManager constructor IL")?;
    if body.instructions.get(assignment) != Some(&korean_language_assignment()) {
        return Err("DataManager does not set Korean as its default Excel language");
    }
    Ok(())
}

fn korean_language_assignment() -> [Instruction; 3] {
    // Discard the DataManager receiver before passing Korean to the LuminaOptions setter.
    [
        Instruction::ldarg(0),
        Instruction::pop(),
        Instruction::ldc_i4(KOREAN_EXCEL_LANGUAGE),
    ]
}

fn default_language_assignment(
    module: &Module,
) -> Result<(Entry<Method>, Range<usize>), &'static str> {
    let class = module
        .find_type_by_full_name("Dalamud.Data.DataManager")
        .ok_or("missing DataManager")?;
    let mut matches = None;
    for constructor in &class.get().methods {
        let method = constructor.get();
        if method.name != ".ctor" {
            continue;
        }
        let Some(body) = &method.body else {
            continue;
        };
        for (index, instruction) in body.instructions.iter().enumerate() {
            if !references(
                instruction,
                OpCode::Callvirt,
                "Lumina.LuminaOptions::set_DefaultExcelLanguage",
            ) {
                continue;
            }
            let start = index
                .checked_sub(3)
                .ok_or("missing DataManager Excel language assignment")?;
            if matches.is_some() || has_internal_entry(body, start, index) {
                return Err("expected a single DataManager default Excel language assignment");
            }
            matches = Some((constructor.clone(), start..index));
        }
    }
    matches.ok_or("missing DataManager default Excel language assignment")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SheetNameSource {
    Unspecified,
    Argument,
    Local(usize),
    NounParameter,
    Attributive,
}

type ExcelSheets = &'static [(&'static str, SheetNameSource, usize)];
type MethodRule = (&'static str, usize, ExcelSheets);

struct LookupMethod {
    method: Entry<Method>,
    target: &'static str,
    language_width: usize,
    sheets: ExcelSheets,
}

fn lookup_methods(module: &Module) -> Result<Vec<LookupMethod>, Box<dyn Error>> {
    use SheetNameSource::{Argument, Attributive, Local, NounParameter, Unspecified};

    // Each method specifies the language expression length and expected lookup arguments.
    const EVALUATOR: &[MethodRule] = &[
        ("EvaluateFromAddon", 2, &[("Addon", Unspecified, 1)]),
        ("EvaluateFromLobby", 2, &[("Lobby", Unspecified, 1)]),
        (
            "EvaluateFromLogMessage",
            2,
            &[("LogMessage", Unspecified, 1)],
        ),
        ("FormatSheetValue", 2, &[("RawRow", Argument, 1)]),
        (
            "AddSheetRedirectItemDecoration",
            3,
            &[("Item", Unspecified, 1), ("Addon", Unspecified, 2)],
        ),
        ("CreateSheetLink", 3, &[("Status", Unspecified, 1)]),
        (
            "TryResolveFixedClassJobLevel",
            3,
            &[("ClassJob", Unspecified, 1)],
        ),
        (
            "TryResolveFixedMapLink",
            3,
            &[("PlaceName", Unspecified, 1), ("Addon", Unspecified, 1)],
        ),
        (
            "TryResolveFixedTimeRemaining",
            3,
            &[("Addon", Unspecified, 1)],
        ),
        (
            "TryResolveFixedStatusLink",
            3,
            &[("Status", Unspecified, 1)],
        ),
        (
            "TryResolveFixedAutoTranslation",
            3,
            &[
                ("Completion", Unspecified, 2),
                ("RawRow", Local(LOOKUP_TABLE_LOCAL), 1),
                ("RawRow", Local(SLICED_LOOKUP_TABLE_LOCAL), 1),
            ],
        ),
        ("TryResolveLevelPos", 3, &[("PlaceName", Unspecified, 1)]),
    ];
    const NOUN: ExcelSheets = &[("RawRow", NounParameter, 1), ("RawRow", Attributive, 1)];
    const NOUNS: &[MethodRule] = &[
        ("ResolveNounJa", 4, NOUN),
        ("ResolveNounEn", 4, NOUN),
        ("ResolveNounDe", 4, NOUN),
        ("ResolveNounFr", 4, NOUN),
    ];
    const UTIL: &[MethodRule] = &[("GetRandomName", 2, &[("BNpcName", Unspecified, 1)])];
    let groups = [
        (
            "Dalamud.Game.Text.Evaluator.SeStringEvaluator",
            "Dalamud.Data.DataManager::GetExcelSheet",
            EVALUATOR,
        ),
        (
            "Dalamud.Game.Text.Noun.NounProcessor",
            "Lumina.Excel.ExcelModule::GetSheet",
            NOUNS,
        ),
        (
            "Dalamud.Utility.Util",
            "Dalamud.Data.DataManager::GetExcelSheet",
            UTIL,
        ),
    ];
    let mut methods = Vec::new();
    for (owner, target, rules) in groups {
        let class = module
            .find_type_by_full_name(owner)
            .ok_or_else(|| format!("missing {owner}"))?;
        let class = class.get();
        for &(name, language_width, sheets) in rules {
            let mut matches = class
                .methods
                .iter()
                .filter(|method| method.get().name == name);
            let method = matches
                .next()
                .ok_or_else(|| format!("missing {owner}::{name}"))?;
            if matches.next().is_some() {
                return Err(format!("ambiguous Excel lookup method {owner}::{name}").into());
            }
            methods.push(LookupMethod {
                method: method.clone(),
                target,
                language_width,
                sheets,
            });
        }
    }
    Ok(methods)
}

struct LookupArguments {
    language: TypeSig,
    ranges: Vec<Range<usize>>,
}

fn lookup_arguments(
    body: &MethodBody,
    name: &str,
    lookup: &LookupMethod,
) -> Result<LookupArguments, Box<dyn Error>> {
    if !body.init_locals {
        return Err(format!("Excel lookup in {name} needs initialized locals").into());
    }
    let mut language = None;
    let mut ranges = Vec::new();
    let mut counts = vec![0; lookup.sheets.len()];
    for (call, instruction) in body.instructions.iter().enumerate() {
        let Operand::Token(token @ MemberToken::MethodSpec(method)) = &instruction.operand else {
            continue;
        };
        if token.display_name() != lookup.target {
            continue;
        }
        let method = method.get();
        let [TypeSig::ValueType(row)] = method.instantiation.as_slice() else {
            continue;
        };
        let full_name = row.full_name();
        let sheet = match full_name.as_str() {
            "Lumina.Excel.RawRow" => Some("RawRow"),
            full_name => full_name.strip_prefix("Lumina.Excel.Sheets."),
        };
        let Some(sheet) = sheet.filter(|sheet| lookup.sheets.iter().any(|(row, ..)| row == sheet))
        else {
            continue;
        };
        if instruction.opcode != OpCode::Callvirt {
            return Err(format!(
                "unexpected opcode {:?} for {sheet} lookup in {name} at IL instruction {call}",
                instruction.opcode
            )
            .into());
        }
        let (source, name_width) = sheet_name_source(body, call).ok_or_else(|| {
            format!("unrecognized {sheet} lookup sheet name in {name} at IL instruction {call}")
        })?;
        let Some((_, count)) = lookup
            .sheets
            .iter()
            .zip(&mut counts)
            .find(|(rule, _)| rule.0 == sheet && rule.1 == source)
        else {
            return Err(format!(
                "unexpected {source:?} sheet name for {sheet} lookup in {name} at IL instruction {call}"
            ).into());
        };
        let unexpected =
            || format!("unexpected {sheet} lookup arguments in {name} at IL instruction {call}");
        let signature = token.method_sig().ok_or_else(unexpected)?;
        let [parameter, TypeSig::STRING] = &signature.params[..] else {
            return Err(unexpected().into());
        };
        let end = call - name_width;
        let start = end
            .checked_sub(lookup.language_width)
            .ok_or_else(unexpected)?;
        if language.get_or_insert_with(|| parameter.clone()) != parameter {
            return Err(unexpected().into());
        }
        if has_internal_entry(body, start, call) {
            return Err(format!("branch or exception boundary within {sheet} lookup arguments in {name} at IL instruction {call}").into());
        }
        ranges.push(start..end);
        *count += 1;
    }
    for (&(sheet, source, expected), found) in lookup.sheets.iter().zip(counts) {
        if found != expected {
            return Err(
                format!("expected {expected} {sheet} lookups with {source:?} sheet name in {name}, found {found}").into(),
            );
        }
    }
    let language = language.ok_or_else(|| format!("missing Excel lookup in {name}"))?;
    Ok(LookupArguments { language, ranges })
}

fn sheet_name_source(body: &MethodBody, call: usize) -> Option<(SheetNameSource, usize)> {
    use SheetNameSource::{Argument, Attributive, Local, NounParameter, Unspecified};

    let prefix = body.instructions.get(..call)?;
    match prefix {
        [.., name] if name.opcode == OpCode::Ldnull => Some((Unspecified, 1)),
        [.., name] if *name == Instruction::ldarg(2) => Some((Argument, 1)),
        [.., name] if *name == Instruction::ldstr("Attributive") => Some((Attributive, 1)),
        [.., receiver, field]
            if *receiver == Instruction::ldarg(1)
                && references(
                    field,
                    OpCode::Ldfld,
                    "Dalamud.Game.Text.Noun.NounParams::SheetName",
                ) =>
        {
            Some((NounParameter, 2))
        }
        [.., name] => {
            let slot = loaded_local(name)?;
            (body.locals.get(slot) == Some(&TypeSig::STRING)).then_some((Local(slot), 1))
        }
        _ => None,
    }
}

fn local_type<'a>(instruction: &Instruction, locals: &'a [TypeSig]) -> Option<&'a TypeSig> {
    locals.get(loaded_local(instruction)?)
}

fn loaded_local(instruction: &Instruction) -> Option<usize> {
    match (&instruction.opcode, &instruction.operand) {
        (OpCode::Ldloc_0, _) => Some(0),
        (OpCode::Ldloc_1, _) => Some(1),
        (OpCode::Ldloc_2, _) => Some(2),
        (OpCode::Ldloc_3, _) => Some(3),
        (OpCode::Ldloc | OpCode::Ldloc_S, Operand::Local(index)) => Some(usize::from(*index)),
        _ => None,
    }
}

fn has_internal_entry(body: &MethodBody, start: usize, call: usize) -> bool {
    let enters = |label: Label| (start + 1..=call).contains(&label.0);
    body.instructions
        .iter()
        .any(|instruction| match &instruction.operand {
            Operand::Target(label) => enters(*label),
            Operand::Switch(labels) => labels.iter().copied().any(enters),
            _ => false,
        })
        || body.exception_handlers.iter().any(|handler| {
            [
                handler.try_start,
                handler.try_end,
                handler.handler_start,
                handler.handler_end,
            ]
            .into_iter()
            .any(enters)
                || matches!(handler.kind, HandlerKind::Filter(label) if enters(label))
        })
}

fn default_language(width: usize, local: u16) -> Vec<Instruction> {
    // A zero-initialized Nullable<T> passes null and selects Lumina's default.
    let mut argument = vec![Instruction::simple(OpCode::Nop); width - 1];
    argument.push(Instruction::ldloc(local));
    argument
}

fn explicit_language(argument: &[Instruction], language: &TypeSig, locals: &[TypeSig]) -> bool {
    let Some((constructor, producer)) = argument.split_last() else {
        return false;
    };
    let Some(input) = nullable_input(constructor, language) else {
        return false;
    };
    match producer {
        [load] => {
            local_type(load, locals) == Some(input)
                || *load == Instruction::ldarg(1)
                || *load == Instruction::ldc_i4(1)
        }
        [receiver, field] => {
            *receiver == Instruction::ldarg(1)
                && references(
                    field,
                    OpCode::Ldfld,
                    "Dalamud.Game.Text.Evaluator.Internal.SeStringContext::Language",
                )
        }
        [receiver, field, conversion] => {
            *receiver == Instruction::ldarg(1)
                && references(
                    field,
                    OpCode::Ldfld,
                    "Dalamud.Game.Text.Noun.NounParams::Language",
                )
                && references(
                    conversion,
                    OpCode::Call,
                    "Dalamud.Utility.ClientLanguageExtensions::ToLumina",
                )
        }
        _ => false,
    }
}

fn nullable_input<'a>(instruction: &Instruction, language: &'a TypeSig) -> Option<&'a TypeSig> {
    let TypeSig::GenericInst { generic, args } = language else {
        return None;
    };
    let (TypeSig::ValueType(nullable), [input]) = (generic.as_ref(), args.as_slice()) else {
        return None;
    };
    let Operand::Token(MemberToken::MemberRef(constructor)) = &instruction.operand else {
        return None;
    };
    let constructor = constructor.get();
    (nullable.full_name_is("System.Nullable`1")
        && instruction.opcode == OpCode::Newobj
        && constructor.name == ".ctor"
        && matches!(&constructor.parent, MemberRefParent::TypeSpec(ty) if &ty.get().signature == language))
    .then_some(input)
}

fn references(instruction: &Instruction, opcode: OpCode, name: &str) -> bool {
    instruction.opcode == opcode
        && matches!(&instruction.operand, Operand::Token(token) if token.display_name() == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hao::dotnet::entries::{MemberRef, TypeDefOrRef, TypeRef, TypeSpec};

    #[test]
    fn language_local_must_match_the_nullable_input_type() {
        let nullable = TypeDefOrRef::TypeRef(Entry::new(TypeRef {
            namespace: "System".into(),
            name: "Nullable`1".into(),
            ..TypeRef::default()
        }));
        let language = TypeSig::GenericInst {
            generic: Box::new(TypeSig::ValueType(nullable)),
            args: vec![TypeSig::INT32],
        };
        let constructor = Instruction::new(
            OpCode::Newobj,
            MemberToken::MemberRef(Entry::new(MemberRef {
                parent: MemberRefParent::TypeSpec(Entry::new(TypeSpec {
                    signature: language.clone(),
                    ..TypeSpec::default()
                })),
                name: ".ctor".into(),
                ..MemberRef::default()
            }))
            .into(),
        );
        let locals = [TypeSig::STRING, TypeSig::INT32];
        for load in [
            Instruction::ldloc(1),
            Instruction::new(OpCode::Ldloc_S, Operand::Local(1)),
            Instruction::new(OpCode::Ldloc, Operand::Local(1)),
        ] {
            assert!(explicit_language(
                &[load, constructor.clone()],
                &language,
                &locals
            ));
        }
        assert!(!explicit_language(
            &[Instruction::ldloc(0), constructor],
            &language,
            &locals
        ));
    }

    #[test]
    fn lookup_arguments_must_run_before_the_call() {
        let mut body = MethodBody {
            instructions: vec![Instruction::new(OpCode::Br, Operand::Target(Label(1)))],
            ..MethodBody::default()
        };
        assert!(!has_internal_entry(&body, 1, 4));

        body.instructions = vec![Instruction::new(OpCode::Br, Operand::Target(Label(4)))];
        assert!(has_internal_entry(&body, 1, 4));

        body.instructions = vec![Instruction::new(
            OpCode::Switch,
            Operand::Switch(vec![Label(1), Label(3), Label(5)]),
        )];
        assert!(has_internal_entry(&body, 1, 4));
    }
}
