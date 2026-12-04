use std::path::Path;
use std::process::Command;

const UNKNOWN: &str = "unknown";

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (output.status.success() && !text.is_empty()).then(|| text.to_owned())
}

fn watch_git_state() {
    let mut watched = vec![
        git(&["rev-parse", "--git-path", "HEAD"]),
        git(&["rev-parse", "--git-path", "logs/HEAD"]),
        git(&["rev-parse", "--git-path", "packed-refs"]),
    ];
    if let Some(head) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watched.push(git(&["rev-parse", "--git-path", &head]));
    }
    for path in watched.into_iter().flatten() {
        if Path::new(&path).exists() {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}

fn is_commit(text: &str) -> bool {
    (7..=64).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn utc_timestamp(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let seconds = epoch.rem_euclid(86_400);
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds / 3_600,
        seconds % 3_600 / 60,
        seconds % 60
    )
}

/// A supplied commit never borrows its date from git, which may describe a different commit.
fn resolve(
    supplied_commit: Option<&str>,
    source_date_epoch: Option<&str>,
    git: impl Fn(&[&str]) -> Option<String>,
) -> Result<(String, String), String> {
    let supplied = supplied_commit.map(str::trim).filter(|value| !value.is_empty());
    let epoch_override = source_date_epoch.and_then(|value| value.trim().parse::<i64>().ok());
    let (commit, git_epoch) = match supplied {
        Some(value) if is_commit(value) => (value.to_ascii_lowercase(), None),
        Some(value) => {
            return Err(format!(
                "GENAIMAGE_BUILD_COMMIT must be a hexadecimal commit or unset, not {value:?}"
            ))
        }
        None => match git(&["rev-parse", "HEAD"]).filter(|value| is_commit(value)) {
            Some(commit) => {
                let epoch = git(&["show", "-s", "--format=%ct", "HEAD"])
                    .and_then(|value| value.parse::<i64>().ok());
                (commit, epoch)
            }
            None => (UNKNOWN.to_owned(), None),
        },
    };
    let date = epoch_override
        .or(git_epoch)
        .map_or_else(|| UNKNOWN.to_owned(), utc_timestamp);
    Ok((commit, date))
}

fn emit() {
    println!("cargo:rerun-if-env-changed=GENAIMAGE_BUILD_COMMIT");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    watch_git_state();
    let (commit, commit_date) = resolve(
        std::env::var("GENAIMAGE_BUILD_COMMIT").ok().as_deref(),
        std::env::var("SOURCE_DATE_EPOCH").ok().as_deref(),
        git,
    )
    .unwrap_or_else(|message| panic!("{message}"));
    println!("cargo:rustc-env=GENAIMAGE_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=GENAIMAGE_COMMIT_DATE={commit_date}");
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "7b5a938d2c29ae428b6a1f3e166a066c7edaf80f";

    fn fake_git(args: &[&str]) -> Option<String> {
        match args {
            ["rev-parse", "HEAD"] => Some(HASH.into()),
            ["show", ..] => Some("1700000000".into()),
            _ => None,
        }
    }

    fn no_git(_: &[&str]) -> Option<String> {
        None
    }

    #[test]
    fn commits_are_hexadecimal_of_plausible_length() {
        assert!(is_commit(HASH) && is_commit("abcDEF1"));
        for bad in ["", "abc123", "unknown", "g1234567", "7b5a938 ", &"a".repeat(65)] {
            assert!(!is_commit(bad), "{bad:?}");
        }
    }

    #[test]
    fn timestamps_are_utc_and_handle_leap_days() {
        assert_eq!(utc_timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_timestamp(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc_timestamp(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(utc_timestamp(4_107_542_399), "2100-02-28T23:59:59Z");
        assert_eq!(utc_timestamp(4_107_542_400), "2100-03-01T00:00:00Z");
    }

    #[test]
    fn git_supplies_commit_and_commit_date() {
        let (commit, date) = resolve(None, None, fake_git).unwrap();
        assert_eq!((commit.as_str(), date.as_str()), (HASH, "2023-11-14T22:13:20Z"));
    }

    #[test]
    fn without_git_or_environment_everything_is_unknown() {
        assert_eq!(resolve(None, None, no_git).unwrap(), (UNKNOWN.into(), UNKNOWN.into()));
        assert_eq!(resolve(Some("  "), Some("soon"), no_git).unwrap().1, UNKNOWN);
    }

    #[test]
    fn a_supplied_commit_never_takes_its_date_from_git() {
        let (commit, date) = resolve(Some("ABCDEF1"), None, fake_git).unwrap();
        assert_eq!((commit.as_str(), date.as_str()), ("abcdef1", UNKNOWN));
    }

    #[test]
    fn source_date_epoch_wins_over_the_git_commit_time() {
        let (commit, date) = resolve(None, Some("951782400"), fake_git).unwrap();
        assert_eq!((commit.as_str(), date.as_str()), (HASH, "2000-02-29T00:00:00Z"));
        let (_, supplied) = resolve(Some(HASH), Some("0"), fake_git).unwrap();
        assert_eq!(supplied, "1970-01-01T00:00:00Z");
    }

    #[test]
    fn a_malformed_supplied_commit_is_refused_not_replaced_by_git() {
        let error = resolve(Some("not-a-commit"), None, fake_git).unwrap_err();
        assert!(error.contains("or unset"), "{error}");
    }
}
