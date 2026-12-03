//! What the release suite stamped as it built this: the release, its
//! repository and server, and when. A local build has none.

/// The release tag (`v0.1.<n>`), empty in a local build.
pub const VERSION: &str = match option_env!("VERSION") {
    Some(v) => v,
    None => "",
};
/// owner/name.
pub const REPO: &str = match option_env!("GITHUB_REPOSITORY") {
    Some(v) => v,
    None => "",
};
pub const SERVER: &str = match option_env!("GITHUB_SERVER_URL") {
    Some(v) => v,
    None => "",
};
/// Unix seconds, as the Rust release suite stamps it.
pub const BUILD_TIME: &str = match option_env!("BUILD_TIME") {
    Some(v) => v,
    None => "",
};

/// The build time as the Go builds were stamped, RFC 3339 in UTC with
/// milliseconds (`2026-11-19T22:00:00.000Z`); a stamp that isn't Unix
/// seconds is given as it is, and none is "".
pub fn build_time_rfc3339(stamp: &str) -> String {
    let Ok(secs) = stamp.parse::<i64>() else {
        return stamp.to_string();
    };
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    #[test]
    fn build_time_as_go_stamped_it() {
        assert_eq!(super::build_time_rfc3339("1795125600"), "2026-11-19T22:00:00.000Z");
        assert_eq!(super::build_time_rfc3339("0"), "1970-01-01T00:00:00.000Z");
        assert_eq!(super::build_time_rfc3339("951782400"), "2000-02-29T00:00:00.000Z");
        assert_eq!(super::build_time_rfc3339("2026-11-19T22:00:00.000Z"), "2026-11-19T22:00:00.000Z");
        assert_eq!(super::build_time_rfc3339(""), "");
    }
}
