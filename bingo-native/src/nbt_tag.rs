//! The server logic's NBT (`horizon_bingo::nbt::Nbt`) as the mod API's tag, for what the API takes as a tag (a dialog).
use horizon_bingo::nbt::Nbt;
use mod_api::Tag;

/// The same value as a tag. Floats keep their bits, as the API's tags do.
pub fn to_tag(nbt: &Nbt) -> Tag {
    match nbt {
        Nbt::Byte(v) => Tag::Byte(*v),
        Nbt::Short(v) => Tag::Short(*v),
        Nbt::Int(v) => Tag::Int(*v),
        Nbt::Long(v) => Tag::Long(*v),
        Nbt::Float(v) => Tag::Float(v.to_bits()),
        Nbt::Double(v) => Tag::Double(v.to_bits()),
        Nbt::ByteArray(v) => Tag::ByteArray(v.clone()),
        Nbt::String(v) => Tag::String(v.as_str().into()),
        Nbt::List { items, .. } => Tag::List(items.iter().map(to_tag).collect()),
        Nbt::Compound(entries) => Tag::Compound(
            entries
                .iter()
                .map(|(key, value)| (key.as_str().into(), to_tag(value)))
                .collect(),
        ),
        Nbt::IntArray(v) => Tag::IntArray(v.clone()),
        Nbt::LongArray(v) => Tag::LongArray(v.clone()),
    }
}
