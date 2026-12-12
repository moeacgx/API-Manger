//! 运营助手脱敏领域与知识持久服务；不包含 HTTP、真实业务命令或外部工具适配器。
pub mod evidence;
pub mod knowledge;
pub mod preview;
pub mod store;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Id(String);
impl TryFrom<String> for Id {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(&value).map_err(|_| "invalid_id")
    }
}

impl Id {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn new(value: &str) -> Result<Self, Error> {
        if value.is_empty()
            || value.len() > 96
            || !value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-:".contains(&c))
        {
            return Err(Error::Invalid);
        }
        Ok(Self(value.to_owned()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub instance: Id,
    pub channel: Id,
    pub group: Id,
    pub model: Id,
}

/// 固定错误不回显适配器异常、用户请求或第三方内容。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Error {
    Unauthenticated,
    Invalid,
    Forbidden,
    NotFound,
    Conflict,
    Expired,
    EvidenceInsufficient,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssistantRole {
    CatalogTags,
    Operations,
}

/// 身份必须由认证后的应用层提供，不从模型输出或浏览器 Cookie 构造。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Actor {
    User(Id),
    Agent(AssistantRole),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Permission {
    ExplainOperations,
    PreviewRouting,
    PreviewIntake,
    PreviewCleanup,
    SuggestKnowledge,
    EditKnowledge,
    ConfirmKnowledge,
    RollbackKnowledge,
    InvalidateKnowledge,
}

/// 应用命令与助手预览共用的范围授权端口；实际认证、审批、事务仍由后续适配器实现。
pub trait CommandAuthorizer {
    fn allows(&self, actor: &Actor, permission: Permission, target: &Target) -> bool;
}

pub struct Access<'a, R, A> {
    pub reader: &'a R,
    pub authorizer: &'a A,
    pub actor: &'a Actor,
    pub now: u64,
    pub policy: evidence::Policy,
}

impl<R: evidence::EvidenceRead, A: CommandAuthorizer> Access<'_, R, A> {
    pub(crate) fn require(&self, permission: Permission, target: &Target) -> Result<(), Error> {
        if matches!(self.actor, Actor::Agent(AssistantRole::CatalogTags))
            || !self.authorizer.allows(self.actor, permission, target)
        {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    pub(crate) fn snapshot(&self, target: &Target) -> Result<evidence::Snapshot, Error> {
        self.require(Permission::ExplainOperations, target)?;
        let snapshot = self.reader.read(target)?;
        if snapshot.target != *target {
            return Err(Error::Forbidden);
        }
        evidence::assess(&snapshot, self.now, self.policy)?;
        Ok(snapshot)
    }
}
