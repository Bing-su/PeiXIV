use std::{error::Error, ops::Range};

use hao::Module;
use hao::dotnet::entries::{Entry, Method};
use hao::dotnet::il::{Instruction, MemberToken, MethodBody, OpCode, Operand};

use crate::compatibility::{ClientSignature, Compatibility};
use crate::dalamud::Distribution;

const KEY_STATE: &str = "Dalamud.Game.ClientState.Keys.KeyStateAddressResolver";

pub(crate) fn apply(
    distribution: &Distribution,
    profile: &Compatibility,
) -> Result<(), Box<dyn Error>> {
    let method = find_method(&distribution.core, KEY_STATE, "Setup64Bit")?;
    let mut method = method.get_mut();
    let body = method.body.as_mut().ok_or("missing KeyState IL")?;
    for signature in &profile.key_state {
        check_literal(body, &signature.original, 1)?;
        check_literal(body, &signature.korean, 0)?;
        body.replace_operand(
            &Operand::from(signature.original.as_str()),
            Operand::from(signature.korean.as_str()),
        );
    }

    for signature in &profile.client_structs {
        let module = &distribution.client_structs;
        let method = address_initializer(module, signature)?;
        let mut method = method.get_mut();
        let body = method
            .body
            .as_mut()
            .ok_or("missing address initializer IL")?;
        let range = address_arguments(body, signature)?;
        body.instructions
            .splice(range, patched_address_arguments(module, signature)?);
    }
    Ok(())
}

pub(crate) fn verify(
    distribution: &Distribution,
    profile: &Compatibility,
) -> Result<(), Box<dyn Error>> {
    let method = find_method(&distribution.core, KEY_STATE, "Setup64Bit")?;
    let method = method.get();
    let body = method.body.as_ref().ok_or("missing KeyState IL")?;
    for signature in &profile.key_state {
        check_literal(body, &signature.original, 0)?;
        check_literal(body, &signature.korean, 1)?;
    }

    for signature in &profile.client_structs {
        let module = &distribution.client_structs;
        let method = address_initializer(module, signature)?;
        let method = method.get();
        let body = method
            .body
            .as_ref()
            .ok_or("missing address initializer IL")?;
        let range = address_arguments(body, signature)?;
        let expected = patched_address_arguments(module, signature)?;
        if body.instructions.get(range) != Some(expected.as_slice()) {
            return Err(
                format!("incorrect patched address arguments for {}", signature.name).into(),
            );
        }
    }
    Ok(())
}

fn check_literal(body: &MethodBody, text: &str, expected: usize) -> Result<(), Box<dyn Error>> {
    let literal = Instruction::ldstr(text);
    let count = body
        .instructions
        .iter()
        .filter(|op| **op == literal)
        .count();
    if count != expected {
        return Err(
            format!("KeyState expected {expected} occurrences of {text}, found {count}").into(),
        );
    }
    Ok(())
}

fn find_method(module: &Module, owner: &str, name: &str) -> Result<Entry<Method>, Box<dyn Error>> {
    module
        .find_type_by_full_name(owner)
        .and_then(|ty| ty.get().find_method(name))
        .ok_or_else(|| format!("missing {owner}::{name}").into())
}

fn address_initializer(
    module: &Module,
    signature: &ClientSignature,
) -> Result<Entry<Method>, Box<dyn Error>> {
    let (owner, _) = signature
        .name
        .rsplit_once('.')
        .ok_or("invalid address name")?;
    find_method(module, &format!("{owner}/Addresses"), ".cctor")
}

fn address_arguments(
    body: &MethodBody,
    signature: &ClientSignature,
) -> Result<Range<usize>, Box<dyn Error>> {
    let unsupported = || format!("unexpected address initializer for {}", signature.name);
    // The generated constructor consists of straight-line initializers.
    if !body.exception_handlers.is_empty()
        || body
            .instructions
            .iter()
            .any(|op| matches!(op.operand, Operand::Target(_) | Operand::Switch(_)))
    {
        return Err(unsupported().into());
    }
    let instructions = &body.instructions;
    let name = Instruction::ldstr(signature.name.as_str());
    let start = instructions
        .iter()
        .position(|op| *op == name)
        .ok_or_else(unsupported)?
        + 1;
    let ctor = instructions
        .iter()
        .skip(start)
        .position(|op| matches!(op.opcode, OpCode::Newobj | OpCode::Stsfld))
        .ok_or_else(unsupported)?
        + start;
    let (_, field) = signature.name.rsplit_once('.').ok_or_else(unsupported)?;
    let [ctor_op, store] = instructions.get(ctor..ctor + 2).ok_or_else(unsupported)? else {
        return Err(unsupported().into());
    };
    if ctor_op.opcode != OpCode::Newobj
        || !matches!(&ctor_op.operand, Operand::Token(MemberToken::MemberRef(member))
            if member.get().name == ".ctor" && member.get().parent.as_type()
                .is_some_and(|ty| ty.full_name() == "InteropGenerator.Runtime.Address"))
        || store.opcode != OpCode::Stsfld
        || !matches!(&store.operand, Operand::Token(MemberToken::Field(member))
            if member.get().name == field)
    {
        return Err(unsupported().into());
    }
    Ok(start..ctor)
}

fn patched_address_arguments(
    module: &Module,
    signature: &ClientSignature,
) -> Result<Vec<Instruction>, Box<dyn Error>> {
    let type_token = |name: &str| {
        module
            .type_refs
            .iter()
            .find(|ty| ty.get().namespace == "System" && ty.get().name == name)
            .cloned()
            .ok_or_else(|| format!("missing System.{name}"))
    };
    let padded_signature = pad_signature(&signature.korean);
    let (mut bytes, mut mask) = (Vec::new(), Vec::new());
    for key in padded_signature.split_ascii_whitespace() {
        if key == "??" {
            bytes.push(0);
            mask.push(0);
        } else {
            bytes.push(u8::from_str_radix(key, 16)?);
            mask.push(u8::MAX);
        }
    }
    let mut il = vec![
        Instruction::ldstr(padded_signature),
        Instruction::ldc_i4(i32::from(signature.relative_offset.is_some())),
        Instruction::newarr(type_token("UInt16")?),
    ];
    if let Some(offset) = signature.relative_offset {
        il.extend([
            Instruction::simple(OpCode::Dup),
            Instruction::ldc_i4(0),
            Instruction::ldc_i4(i32::from(offset)),
            Instruction::simple(OpCode::Stelem_I2),
        ]);
    }
    let uint64 = type_token("UInt64")?;
    for data in [bytes, mask] {
        let (words, []) = data.as_chunks::<8>() else {
            return Err("padded signature must contain whole 64-bit words".into());
        };
        il.extend([
            Instruction::ldc_i4(i32::try_from(words.len())?),
            Instruction::newarr(uint64.clone()),
        ]);
        for (i, word) in words.iter().enumerate() {
            let value = i64::from_le_bytes(*word);
            il.extend([
                Instruction::simple(OpCode::Dup),
                Instruction::ldc_i4(i32::try_from(i)?),
                Instruction::new(OpCode::Ldc_I8, Operand::Int64(value)),
                Instruction::simple(OpCode::Stelem_I8),
            ]);
        }
    }
    il.extend([Instruction::ldc_i4(0), Instruction::simple(OpCode::Conv_I)]);
    Ok(il)
}

fn pad_signature(signature: &str) -> String {
    // InteropGenerator appends a full wildcard word to an aligned signature.
    let bytes = signature.split_ascii_whitespace().count();
    format!("{signature}{}", " ??".repeat(8 - bytes % 8))
}

#[cfg(test)]
mod tests {
    use super::pad_signature;

    #[test]
    fn pads_signatures_like_interop_generator() {
        assert_eq!(pad_signature("48 85 C9"), "48 85 C9 ?? ?? ?? ?? ??");
        assert_eq!(
            pad_signature("48 85 C9 74 ?? 32 C0 C3"),
            "48 85 C9 74 ?? 32 C0 C3 ?? ?? ?? ?? ?? ?? ?? ??"
        );
    }
}
