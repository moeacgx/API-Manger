use api_manger_downstream::{
    BindingError, BindingRequest,
    application::BindingStore,
    domain::{OperationClaim, Reservation, StateChange},
};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

// 仅集成测试编译的合成许可，不是生产授权实现或运行时开关。
pub struct SyntheticAuthorization<S> {
    pub inner: S,
    pub allowed: AtomicBool,
    pub calls: AtomicU32,
}
impl<S> SyntheticAuthorization<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            allowed: AtomicBool::new(true),
            calls: AtomicU32::new(0),
        }
    }
}
impl<S> std::ops::Deref for SyntheticAuthorization<S> {
    type Target = S;
    fn deref(&self) -> &S {
        &self.inner
    }
}
impl<S: BindingStore> BindingStore for SyntheticAuthorization<S> {
    async fn reserve(&self, request: &BindingRequest) -> Result<Reservation, BindingError> {
        self.inner.reserve(request).await
    }
    async fn transition(
        &self,
        claim: &OperationClaim,
        change: &StateChange,
    ) -> Result<(), BindingError> {
        self.inner.transition(claim, change).await
    }
    async fn authorize_submit(
        &self,
        _: &OperationClaim,
        _: &BindingRequest,
    ) -> Result<(), BindingError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.allowed.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(BindingError::Conflict)
        }
    }
}
