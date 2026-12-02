use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Read,
    Configure,
    ApproveBind,
    AgentExecute,
}

impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Configure => "configure",
            Self::ApproveBind => "approve_bind",
            Self::AgentExecute => "agent_execute",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Administrator,
    Reader,
    Configurator,
    Approver,
    Agent,
}

impl Role {
    pub fn allows(self, permission: Permission) -> bool {
        matches!(
            (self, permission),
            (Self::Administrator, _)
                | (Self::Reader, Permission::Read)
                | (Self::Configurator, Permission::Read | Permission::Configure)
                | (Self::Approver, Permission::Read | Permission::ApproveBind)
                | (Self::Agent, Permission::AgentExecute)
        )
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Actor {
    pub id: i64,
    pub login: String,
    pub role: Role,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidInput,
    Unauthenticated,
    Forbidden,
    AlreadyInitialized,
    StaleVersion,
    LastAdministrator,
    RateLimited,
    Unavailable,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn responsibilities_are_distinct() {
        assert!(Role::Reader.allows(Permission::Read));
        assert!(!Role::Reader.allows(Permission::Configure));
        assert!(!Role::Configurator.allows(Permission::ApproveBind));
        assert!(!Role::Approver.allows(Permission::AgentExecute));
        assert!(!Role::Agent.allows(Permission::Read));
        assert!(Role::Agent.allows(Permission::AgentExecute));
    }
}
