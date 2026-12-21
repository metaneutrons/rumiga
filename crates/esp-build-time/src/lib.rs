// SPDX-License-Identifier: GPL-3.0-only

//! The two UTC string literals used by `esp_idf_sys::esp_app_desc!`.
//! Capture the time once so both fields agree even across midnight.

use proc_macro::{Literal, TokenStream, TokenTree};
use std::sync::LazyLock;
use time::{OffsetDateTime, macros::format_description};

static BUILD_TIME: LazyLock<OffsetDateTime> = LazyLock::new(|| {
    option_env!("SOURCE_DATE_EPOCH").map_or_else(OffsetDateTime::now_utc, |epoch| {
        OffsetDateTime::from_unix_timestamp(
            epoch.parse().expect("SOURCE_DATE_EPOCH must be an integer"),
        )
        .expect("SOURCE_DATE_EPOCH outside the supported UTC range")
    })
});

/// Emit a UTC date or time for the firmware descriptor.
///
/// # Panics
///
/// Compilation fails if the build supplies an invalid `SOURCE_DATE_EPOCH`.
///
/// ```
/// use build_time::build_time_utc;
/// const DATE: &str = build_time_utc!("%Y-%m-%d");
/// const TIME: &str = build_time_utc!("%H:%M:%S");
/// assert_eq!((DATE.len(), TIME.len()), (10, 8));
/// ```
///
/// ```compile_fail
/// const UNSUPPORTED: &str = build_time::build_time_utc!("%s");
/// ```
#[proc_macro]
pub fn build_time_utc(input: TokenStream) -> TokenStream {
    let Some(value) = format_utc(*BUILD_TIME, &input.to_string()) else {
        return r#"compile_error!("ESP build time expects %Y-%m-%d or %H:%M:%S")"#
            .parse()
            .expect("valid compile_error invocation");
    };
    TokenTree::Literal(Literal::string(&value)).into()
}

fn format_utc(timestamp: OffsetDateTime, literal: &str) -> Option<String> {
    let format = match literal {
        r#""%Y-%m-%d""# => format_description!("[year]-[month]-[day]"),
        r#""%H:%M:%S""# => format_description!("[hour]:[minute]:[second]"),
        _ => return None,
    };
    timestamp.format(format).ok()
}

#[cfg(test)]
mod tests {
    use super::format_utc;
    use time::macros::datetime;

    #[test]
    fn descriptor_fields_are_zero_padded() {
        let instant = datetime!(2024-02-29 01:02:03 UTC);
        assert_eq!(
            format_utc(instant, r#""%Y-%m-%d""#).as_deref(),
            Some("2024-02-29")
        );
        assert_eq!(
            format_utc(instant, r#""%H:%M:%S""#).as_deref(),
            Some("01:02:03")
        );
        assert_eq!(format_utc(instant, r#""%s""#), None);
    }
}
