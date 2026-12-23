use std::path::{Path, PathBuf};

use super::deadline::Deadline;
use crate::jobs::local_checks::CheckCompletion;

const USAGE: &str = "mork test --resume <lease> --child <pid>";
const CHECKS: &str = "--checks-context";
const DEADLINE: &str = "--deadline";

#[derive(Clone, Copy)]
pub(super) struct ResumeOutput<'a> {
    pub log: Option<&'a Path>,
    pub checks: Option<&'a CheckCompletion>,
    pub deadline: Option<Deadline>,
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
        if let Some(deadline) = self.deadline {
            args.extend([DEADLINE.to_owned(), deadline.to_string()]);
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
    deadline: Option<Deadline>,
}

impl Resume {
    pub(super) fn parse(args: &[String]) -> Result<Self, &'static str> {
        let [resume, lease, child, pid, rest @ ..] = args else { return Err(USAGE) };
        if resume != "--resume" || child != "--child" {
            return Err(USAGE);
        }
        let pid = pid.parse().map_err(|_| USAGE)?;
        let mut args = Self { lease: lease.clone(), pid, log: None, checks: None, deadline: None };
        let mut rest = rest;
        while let [flag, value, next @ ..] = rest {
            match flag.as_str() {
                "--log" => args.log = Some(PathBuf::from(value)),
                CHECKS => {
                    args.checks = Some(serde_json::from_str(value).map_err(|_| "invalid checks handover context")?);
                }
                DEADLINE => args.deadline = Some(Deadline::parse(value).ok_or("invalid deadline in the handover")?),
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
        ResumeOutput { log: self.log.as_deref(), checks: self.checks.as_ref(), deadline: self.deadline }
    }
}
