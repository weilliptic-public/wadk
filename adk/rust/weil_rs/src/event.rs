/// Retention size in bytes used when an `#[event]` type registers its topic.
pub const DEFAULT_RETENTION_BYTES: u64 = 1000;

/// Builds an `#[event]` struct with its `new` constructor and publishes it.
///
/// Each field is written as `name: value`, or just `name` to use a variable of
/// the same name. Evaluates to the result of the event's `emit` method, or the
/// error from `new`.
#[macro_export]
macro_rules! emit {
    ($event:ident($($field:ident $(: $value:expr)?),* $(,)?)) => {{
        match $event::new($($crate::emit!(@value $field $($value)?)),*) {
            Ok(event) => event.emit(),
            Err(err) => Err(err),
        }
    }};
    (@value $field:ident $value:expr) => {
        $value
    };
    (@value $field:ident) => {
        $field
    };
}
