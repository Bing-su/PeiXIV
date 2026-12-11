use std::{error::Error, ops::Range};

use hao::Module;
use hao::dotnet::entries::{Entry, Method};
use hao::dotnet::il::{HandlerKind, Instruction, Label, MethodBody, OpCode, Operand};

const KOREAN_EXCEL_LANGUAGE: i32 = 7; // Lumina.Data.Language.Korean in the audited release.

pub(crate) fn apply(module: &Module) -> Result<(), Box<dyn Error>> {
    set_korean_excel_language(module).map_err(Into::into)
}

pub(crate) fn verify(module: &Module) -> Result<(), Box<dyn Error>> {
    verify_korean_excel_language(module).map_err(Into::into)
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

fn references(instruction: &Instruction, opcode: OpCode, name: &str) -> bool {
    instruction.opcode == opcode
        && matches!(&instruction.operand, Operand::Token(token) if token.display_name() == name)
}

#[cfg(test)]
mod tests {
    use super::*;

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
