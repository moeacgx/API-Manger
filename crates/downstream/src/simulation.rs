//! 确定性本地适配器。可信归属来自模拟器私有映射，不来自渠道可复制字段。
use crate::{application::*, domain::*};
use std::{collections::BTreeMap, sync::Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    SuccessWithId,
    TimeoutBeforeSubmit,
    TimeoutAfterSubmit,
    TimeoutAfterSubmitInvisible,
    SuccessWithoutId,
    PagedReadback,
    PermissionDenied,
    RemoteChanged,
    MultipleCandidates,
    PreflightPageTimeout,
    PostSubmitPageTimeout,
    UnprovenOwnership,
    WrongPointReadId,
    ManualSameName,
    RemoteDisabled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Calls {
    pub revalidate: u32,
    pub pages: u32,
    pub point_reads: u32,
    pub creates: u32,
}

pub struct DeterministicAdapter {
    scenario: Scenario,
    calls: Mutex<Calls>,
    channels: Mutex<BTreeMap<String, ChannelSnapshot>>,
}

impl DeterministicAdapter {
    pub fn new(scenario: Scenario) -> Self {
        Self {
            scenario,
            calls: Mutex::new(Calls::default()),
            channels: Mutex::new(BTreeMap::new()),
        }
    }
    pub fn calls(&self) -> Calls {
        *self.calls.lock().expect("模拟计数器锁")
    }
    pub fn change_model(&self, id: &str, model: &str) {
        if let Some(channel) = self.channels.lock().expect("模拟渠道锁").get_mut(id) {
            channel.models = vec![model.into()]
        }
    }
    pub fn change_multiplier(&self, id: &str, multiplier: &str) {
        if let Some(channel) = self.channels.lock().expect("模拟渠道锁").get_mut(id) {
            channel.multiplier = multiplier.into()
        }
    }
    pub fn seed_manual_channel(&self, id: &str, request: &BindingRequest) {
        self.seed_manual_channel_state(id, request, true);
    }
    pub fn seed_manual_channel_state(&self, id: &str, request: &BindingRequest, enabled: bool) {
        self.channels.lock().expect("模拟渠道锁").insert(
            id.into(),
            ChannelSnapshot {
                channel_id: id.into(),
                instance: request.key.downstream_instance.clone(),
                group: request.group.clone(),
                models: vec![request.model.clone()],
                upstream_line_id: request.key.upstream_line_id.clone(),
                channel_name: request.channel_name.clone(),
                multiplier: request.normalized_multiplier().unwrap_or_default(),
                enabled,
                ownership: OwnershipProof::Unproven,
            },
        );
    }
    pub fn seed_other_line(&self, id: &str, request: &BindingRequest) {
        self.channels.lock().expect("模拟渠道锁").insert(
            id.into(),
            ChannelSnapshot {
                channel_id: id.into(),
                instance: request.key.downstream_instance.clone(),
                group: request.group.clone(),
                models: vec![request.model.clone()],
                upstream_line_id: format!("{}-other", request.key.upstream_line_id),
                channel_name: request.channel_name.clone(),
                multiplier: request.normalized_multiplier().unwrap_or_default(),
                enabled: true,
                ownership: OwnershipProof::LocalBinding(format!(
                    "binding-for-{}",
                    request.key.upstream_line_id
                )),
            },
        );
    }
    fn create_fixture(&self, r: &BindingRequest, binding_id: &str) -> String {
        let id = format!("sim-channel-{binding_id}");
        let changed = self.scenario == Scenario::RemoteChanged;
        let ownership = if self.scenario == Scenario::UnprovenOwnership {
            OwnershipProof::Unproven
        } else {
            OwnershipProof::LocalBinding(binding_id.into())
        };
        self.channels.lock().expect("模拟渠道锁").insert(
            id.clone(),
            ChannelSnapshot {
                channel_id: id.clone(),
                instance: r.key.downstream_instance.clone(),
                group: r.group.clone(),
                models: vec![if changed {
                    "unexpected/model".into()
                } else {
                    r.model.clone()
                }],
                upstream_line_id: r.key.upstream_line_id.clone(),
                channel_name: r.channel_name.clone(),
                multiplier: r.normalized_multiplier().unwrap_or_default(),
                enabled: self.scenario != Scenario::RemoteDisabled,
                ownership,
            },
        );
        if self.scenario == Scenario::MultipleCandidates {
            let duplicate = format!("{id}-duplicate");
            self.channels.lock().expect("模拟渠道锁").insert(
                duplicate.clone(),
                ChannelSnapshot {
                    channel_id: duplicate,
                    instance: r.key.downstream_instance.clone(),
                    group: r.group.clone(),
                    models: vec![r.model.clone()],
                    upstream_line_id: r.key.upstream_line_id.clone(),
                    channel_name: r.channel_name.clone(),
                    multiplier: r.normalized_multiplier().unwrap_or_default(),
                    enabled: true,
                    ownership: OwnershipProof::LocalBinding(binding_id.into()),
                },
            );
        }
        id
    }
}

impl BindingAdapter for DeterministicAdapter {
    async fn revalidate(&self, _: &BindingRequest) -> Result<(), SubmitError> {
        self.calls.lock().expect("模拟计数器锁").revalidate += 1;
        Ok(())
    }
    async fn list_page(&self, r: &BindingRequest, page: u32) -> Result<Page, SubmitError> {
        let mut calls = self.calls.lock().expect("模拟计数器锁");
        calls.pages += 1;
        if self.scenario == Scenario::PreflightPageTimeout && calls.creates == 0 {
            return Err(SubmitError::TemporarilyUnavailable);
        }
        if self.scenario == Scenario::PostSubmitPageTimeout && calls.creates > 0 {
            return Err(SubmitError::TemporarilyUnavailable);
        }
        if self.scenario == Scenario::TimeoutAfterSubmitInvisible {
            return Ok(Page {
                candidates: vec![],
                has_more: false,
            });
        }
        let channels = self.channels.lock().expect("模拟渠道锁");
        let mut candidates: Vec<_> = channels
            .values()
            .filter(|c| {
                c.instance == r.key.downstream_instance
                    && c.group == r.group
                    && (c.channel_name == r.channel_name
                        || (c.models == [r.model.clone()]
                            && c.upstream_line_id != r.key.upstream_line_id))
            })
            .map(|c| CandidateRef {
                channel_id: c.channel_id.clone(),
                page,
                kind: if c.models == [r.model.clone()]
                    && c.upstream_line_id != r.key.upstream_line_id
                {
                    CandidateKind::SameModelDifferentLine
                } else {
                    CandidateKind::SameName
                },
                owner_binding_id: match &c.ownership {
                    OwnershipProof::LocalBinding(id) => Some(id.clone()),
                    OwnershipProof::Unproven => None,
                },
            })
            .collect();
        candidates.sort_by(|a, b| a.channel_id.cmp(&b.channel_id));
        if self.scenario == Scenario::PagedReadback && calls.creates > 0 && page == 1 {
            return Ok(Page {
                candidates: vec![],
                has_more: true,
            });
        }
        let offset = if self.scenario == Scenario::PagedReadback && calls.creates > 0 {
            (page.saturating_sub(2)) as usize
        } else {
            (page - 1) as usize * 2
        };
        let size = if self.scenario == Scenario::PagedReadback && calls.creates > 0 {
            1
        } else {
            2
        };
        let selected: Vec<_> = candidates
            .into_iter()
            .skip(offset)
            .take(size)
            .map(|mut c| {
                c.page = page;
                c
            })
            .collect();
        let has_more = if self.scenario == Scenario::PagedReadback && calls.creates > 0 {
            page == 1
        } else {
            offset + selected.len()
                < channels
                    .values()
                    .filter(|c| {
                        c.instance == r.key.downstream_instance
                            && c.group == r.group
                            && (c.channel_name == r.channel_name
                                || (c.models == [r.model.clone()]
                                    && c.upstream_line_id != r.key.upstream_line_id))
                    })
                    .count()
        };
        Ok(Page {
            candidates: selected,
            has_more,
        })
    }
    async fn read_channel(
        &self,
        id: &str,
        expected_binding_id: &str,
    ) -> Result<ChannelSnapshot, SubmitError> {
        self.calls.lock().expect("模拟计数器锁").point_reads += 1;
        let found = self
            .channels
            .lock()
            .expect("模拟渠道锁")
            .get(id)
            .cloned()
            .ok_or(SubmitError::RejectedConflict)?;
        let mut found = found;
        if found.ownership != OwnershipProof::LocalBinding(expected_binding_id.into()) {
            found.ownership = OwnershipProof::Unproven;
        }
        if self.scenario == Scenario::WrongPointReadId {
            let mut wrong = found;
            wrong.channel_id = format!("{id}-wrong");
            return Ok(wrong);
        }
        Ok(found)
    }
    async fn create(
        &self,
        r: &BindingRequest,
        binding_id: &str,
    ) -> Result<Option<String>, SubmitError> {
        self.calls.lock().expect("模拟计数器锁").creates += 1;
        match self.scenario {
            Scenario::TimeoutBeforeSubmit => Err(SubmitError::DefinitelyNotSubmitted),
            Scenario::TimeoutAfterSubmit | Scenario::TimeoutAfterSubmitInvisible => {
                self.create_fixture(r, binding_id);
                Err(SubmitError::OutcomeUnknown)
            }
            Scenario::PermissionDenied => Err(SubmitError::PermissionDenied),
            _ => {
                let id = self.create_fixture(r, binding_id);
                if matches!(
                    self.scenario,
                    Scenario::SuccessWithoutId
                        | Scenario::PagedReadback
                        | Scenario::MultipleCandidates
                        | Scenario::PostSubmitPageTimeout
                ) {
                    Ok(None)
                } else {
                    Ok(Some(id))
                }
            }
        }
    }
    fn is_simulated(&self) -> bool {
        true
    }
}
