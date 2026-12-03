static COLON: char = ':';
static FORWARD_SLASH: char = '/';
/// A trailing `*` turns a read of the key into a prefix query on the
/// platform, so a key ending in it can be written but never read back on its
/// own.
static ASTERISK: char = '*';
/// A trailing `~` turns a read of the key into a range query on the
/// platform, so a key ending in it can be written but never read back on its
/// own.
static TILDA: char = '~';

static INVALID_KEY_CHARS: [char; 4] = [COLON, FORWARD_SLASH, ASTERISK, TILDA];

pub const INVALID_KEY_ERROR: &str =
    "invalid key - contains reserved characters. Must not contain : ~ / *";

// checks if the key is valid (does not contain invalid characters)
// this is to safeguard against potential parsing issues downstream: `:` and
// `/` are separators in the platform's storage keys, and `*` is read as a
// prefix-query marker
pub fn is_valid_key(key: &str) -> bool {
    !key.is_empty() && key.chars().all(|c| !INVALID_KEY_CHARS.contains(&c))
}

/// Zero-pads to 20 digits so lexicographic sort matches numeric sort
/// (the largest `u64` is 20 digits). Mirrors `w_utils::basicutils::pad_me`
/// on the platform side (contracts can't depend on that crate directly,
/// so this is the wasm-compatible equivalent).
pub fn pad_me(value: u64) -> String {
    format!("{:0>20}", value)
}

/// Column key for a subgroup-scoped, sequence-numbered record —
/// `"SUBGROUP_<subgroup>\0<padded_seq>"`. `\u{0}` (NUL) separates the
/// subgroup from the sequence number unambiguously, regardless of what
/// characters the subgroup name contains.
pub fn subgroup_key(subgroup: &str, seq: u64) -> String {
    format!("SUBGROUP_{subgroup}\u{0}{}", pad_me(seq))
}
