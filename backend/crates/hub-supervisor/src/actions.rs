//! Which action is allowed in which status. Mirrors `frontend/src/serviceActions.ts`.

use std::fmt;

use hub_core::ServiceStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Run,
    Stop,
    Restart,
    Build,
    BuildRestart,
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Run => "run",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Build => "build",
            Self::BuildRestart => "build and restart",
        })
    }
}

/// Why an action is not allowed right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("it is starting")]
    Starting,
    #[error("it is stopping")]
    Stopping,
    #[error("it is building")]
    Building,
    #[error("it is already running")]
    AlreadyRunning,
    #[error("it is not running")]
    NotRunning,
    #[error("it has no run command")]
    NoRunCommand,
    #[error("it has no build command")]
    NoBuildCommand,
}

/// The facts about a service that decide which actions are allowed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Facts<'a> {
    pub status: &'a ServiceStatus,
    /// The service process is alive.
    pub active: bool,
    pub has_run: bool,
    pub has_build: bool,
}

pub(crate) fn check(action: Action, facts: Facts<'_>) -> Result<(), Refusal> {
    match facts.status {
        ServiceStatus::Stopping => return Err(Refusal::Stopping),
        ServiceStatus::Building => return Err(Refusal::Building),
        ServiceStatus::Starting if action != Action::Stop => return Err(Refusal::Starting),
        ServiceStatus::Starting => return Ok(()),
        _ => {}
    }
    let require = |met: bool, otherwise: Refusal| if met { Ok(()) } else { Err(otherwise) };
    match action {
        Action::Run => {
            require(!facts.active, Refusal::AlreadyRunning)?;
            require(facts.has_run, Refusal::NoRunCommand)
        }
        Action::Stop | Action::Restart => require(facts.active, Refusal::NotRunning),
        Action::Build => require(facts.has_build, Refusal::NoBuildCommand),
        Action::BuildRestart => {
            require(facts.has_build, Refusal::NoBuildCommand)?;
            require(facts.has_run, Refusal::NoRunCommand)
        }
    }
}

#[cfg(test)]
mod tests {
    use hub_core::ExitReason;

    use super::Action::{Build, BuildRestart, Restart, Run, Stop};
    use super::*;

    fn allowed(status: ServiceStatus, active: bool) -> Vec<Action> {
        [Run, Stop, Restart, Build, BuildRestart]
            .into_iter()
            .filter(|action| {
                let facts = Facts {
                    status: &status,
                    active,
                    has_run: true,
                    has_build: true,
                };
                check(*action, facts).is_ok()
            })
            .collect()
    }

    #[test]
    fn allowed_actions_follow_the_status() {
        let exited = ServiceStatus::Exited {
            reason: ExitReason::Code(1),
        };

        assert_eq!(
            allowed(ServiceStatus::Stopped, false),
            [Run, Build, BuildRestart]
        );
        assert_eq!(allowed(exited, false), [Run, Build, BuildRestart]);
        assert_eq!(
            allowed(ServiceStatus::Running, true),
            [Stop, Restart, Build, BuildRestart]
        );
        assert_eq!(allowed(ServiceStatus::Starting, true), [Stop]);
        assert_eq!(allowed(ServiceStatus::Stopping, true), []);
        assert_eq!(allowed(ServiceStatus::Building, true), []);
        assert_eq!(allowed(ServiceStatus::Building, false), []);
    }

    #[test]
    fn missing_commands_are_refused() {
        let facts = Facts {
            status: &ServiceStatus::Stopped,
            active: false,
            has_run: false,
            has_build: false,
        };

        assert_eq!(check(Run, facts), Err(Refusal::NoRunCommand));
        assert_eq!(check(Build, facts), Err(Refusal::NoBuildCommand));
        assert_eq!(
            check(
                BuildRestart,
                Facts {
                    has_build: true,
                    ..facts
                }
            ),
            Err(Refusal::NoRunCommand)
        );
    }
}
