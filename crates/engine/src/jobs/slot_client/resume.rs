use std::path::{Path, PathBuf};

use crate::jobs::local_checks::CheckCompletion;

const USAGE: &str = "mork test --resume <lease> --child <pid>";
const CHECKS: &str = "--checks-context";

#[derive(Clone, Copy)]
pub(super) struct ResumeOutput<'a> {
    pub log: Option<&'a Path>,
    pub checks: Option<&'a CheckCompletion>,
}

impl ResumeOutput<'_> {
    pub(super) fn args(&self, lease: &str, pid: i32) -> serde_json::Result<Vec<String>> {
        let mut args = vec!["test".to_owned(), "--resume".into(), lease.into(), "--child".into(), pid.to_string()];
        if let Some(path) = self.log {
            args.extend(["--log".to_owned(), path.display().to_string()]);
        }
        if let Some(checks) = self.checks {
            args.extend([CHECKS.to_owned(), serde_json::to_string(checks)?]);
        }
        Ok(args)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Resume {
    pub lease: String,
    pub pid: i32,
    log: Option<PathBuf>,
    checks: Option<CheckCompletion>,
}

impl Resume {
    pub(super) fn parse(args: &[String]) -> Result<Self, &'static str> {
        let [resume, lease, child, pid, rest @ ..] = args else { return Err(USAGE) };
        if resume != "--resume" || child != "--child" {
            return Err(USAGE);
        }
        let pid = pid.parse().map_err(|_| USAGE)?;
        let mut args = Self { lease: lease.clone(), pid, log: None, checks: None };
        let mut rest = rest;
        while let [flag, value, next @ ..] = rest {
            match flag.as_str() {
                "--log" => args.log = Some(PathBuf::from(value)),
                CHECKS => {
                    args.checks = Some(serde_json::from_str(value).map_err(|_| "invalid checks handover context")?);
                }
                _ => return Err(USAGE),
            }
            rest = next;
        }
        if !rest.is_empty() {
            return Err(USAGE);
        }
        Ok(args)
    }

    pub(super) fn output(&self) -> ResumeOutput<'_> {
        ResumeOutput { log: self.log.as_deref(), checks: self.checks.as_ref() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_context_survives_repeated_handovers_without_a_log() -> Result<(), Box<dyn std::error::Error>> {
        let checks = CheckCompletion {
            root: "/work/clone with spaces".into(),
            report: "/seat/io with spaces/checks.json".into(),
            hidden: true,
        };
        let output = ResumeOutput { log: None, checks: Some(&checks) };
        let args = output.args("lease", 123)?;
        let first = Resume::parse(&args[1..])?;
        assert_eq!(first.checks.as_ref(), Some(&checks));
        assert_eq!(first.log, None);
        let args = first.output().args(&first.lease, first.pid)?;
        assert_eq!(Resume::parse(&args[1..])?, first);

        let output = ResumeOutput { log: Some(Path::new("/seat/run.log")), checks: None };
        let args = output.args("lease", 123)?;
        assert_eq!(args, ["test", "--resume", "lease", "--child", "123", "--log", "/seat/run.log"]);
        let resumed = Resume::parse(&args[1..])?;
        assert_eq!(resumed.log.as_deref(), output.log);
        assert_eq!(resumed.checks, None);
        Ok(())
    }
}
