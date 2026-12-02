//! 确定性本地适配器。返回的所有状态均为模拟数据，不代表真实下游能力。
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
    fn create_fixture(&self, request: &BindingRequest, binding_id: &str) -> String {
        let channel_id = format!("sim-channel-{binding_id}");
        let changed = self.scenario == Scenario::RemoteChanged;
        self.channels.lock().expect("模拟渠道锁").insert(
            channel_id.clone(),
            ChannelSnapshot {
                channel_id: channel_id.clone(),
                managed_binding_ref: Some(binding_id.to_owned()),
                instance: request.key.downstream_instance.clone(),
                group: request.group.clone(),
                models: vec![if changed {
                    "unexpected/model".into()
                } else {
                    request.model.clone()
                }],
                multiplier: request.multiplier.clone(),
                enabled: true,
            },
        );
        if self.scenario == Scenario::MultipleCandidates {
            self.channels.lock().expect("模拟渠道锁").insert(
                format!("{channel_id}-duplicate"),
                ChannelSnapshot {
                    channel_id: format!("{channel_id}-duplicate"),
                    managed_binding_ref: Some(binding_id.to_owned()),
                    instance: request.key.downstream_instance.clone(),
                    group: request.group.clone(),
                    models: vec![request.model.clone()],
                    multiplier: request.multiplier.clone(),
                    enabled: true,
                },
            );
        }
        channel_id
    }
}

impl BindingAdapter for DeterministicAdapter {
    async fn revalidate(&self, _: &BindingRequest) -> Result<(), SubmitError> {
        self.calls.lock().expect("模拟计数器锁").revalidate += 1;
        Ok(())
    }
    async fn list_page(&self, request: &BindingRequest, page: u32) -> Result<Page, SubmitError> {
        let mut calls = self.calls.lock().expect("模拟计数器锁");
        calls.pages += 1;
        let channels = self.channels.lock().expect("模拟渠道锁");
        if self.scenario == Scenario::TimeoutAfterSubmitInvisible {
            return Ok(Page {
                candidates: vec![],
                has_more: false,
            });
        }
        let ids: Vec<_> = channels
            .values()
            .filter(|c| {
                c.instance == request.key.downstream_instance
                    && c.group == request.group
                    && c.models == [request.model.clone()]
            })
            .map(|c| c.channel_id.clone())
            .collect();
        if self.scenario == Scenario::PagedReadback && page == 1 {
            return Ok(Page {
                candidates: vec![],
                has_more: true,
            });
        }
        let effective_page = if self.scenario == Scenario::PagedReadback {
            page - 1
        } else {
            page
        };
        let selected = if effective_page == 1 {
            ids.first().cloned()
        } else if effective_page == 2 {
            ids.get(1).cloned()
        } else {
            None
        };
        Ok(Page {
            candidates: selected
                .map(|channel_id| vec![CandidateRef { channel_id, page }])
                .unwrap_or_default(),
            has_more: (self.scenario == Scenario::PagedReadback && page == 1)
                || (self.scenario == Scenario::MultipleCandidates
                    && effective_page == 1
                    && ids.len() > 1),
        })
    }
    async fn read_channel(&self, id: &str) -> Result<ChannelSnapshot, SubmitError> {
        self.calls.lock().expect("模拟计数器锁").point_reads += 1;
        self.channels
            .lock()
            .expect("模拟渠道锁")
            .get(id)
            .cloned()
            .ok_or(SubmitError::RejectedConflict)
    }
    async fn create(
        &self,
        request: &BindingRequest,
        binding_id: &str,
    ) -> Result<Option<String>, SubmitError> {
        self.calls.lock().expect("模拟计数器锁").creates += 1;
        match self.scenario {
            Scenario::TimeoutBeforeSubmit => Err(SubmitError::DefinitelyNotSubmitted),
            Scenario::TimeoutAfterSubmit => {
                self.create_fixture(request, binding_id);
                Err(SubmitError::OutcomeUnknown)
            }
            Scenario::TimeoutAfterSubmitInvisible => {
                self.create_fixture(request, binding_id);
                Err(SubmitError::OutcomeUnknown)
            }
            Scenario::PermissionDenied => Err(SubmitError::PermissionDenied),
            _ => {
                let id = self.create_fixture(request, binding_id);
                if self.scenario == Scenario::SuccessWithoutId
                    || self.scenario == Scenario::PagedReadback
                    || self.scenario == Scenario::MultipleCandidates
                {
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
