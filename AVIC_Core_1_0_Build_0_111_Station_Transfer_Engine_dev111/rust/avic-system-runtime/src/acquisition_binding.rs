//! Trusted Station-to-Worker acquisition session binding.
//!
//! This is the post-authentication admission fence shared by Linux UDS and
//! Windows Named Pipe adapters. Transport adapters MUST first authenticate the
//! OS peer (PID plus platform identity) against the Supervisor-pinned Worker
//! process. Only then may they construct this binding and admit AVAQ requests.
//! This module does not authenticate an OS peer or own a socket/pipe.

use crate::acquisition_contract::{
    AcquisitionContractError, AcquisitionReadRequest, AcquisitionReadResult,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcquisitionSessionIdentity {
    pub station_id: String,
    pub artifact_id: String,
    pub generation: u64,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub worker_epoch: u64,
    pub worker_session_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionBindingError {
    InvalidIdentity,
    Contract(AcquisitionContractError),
    SessionIdentityMismatch,
    ResultDoesNotMatchRequest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedAcquisitionBinding {
    identity: AcquisitionSessionIdentity,
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}

impl AuthenticatedAcquisitionBinding {
    /// Construct only after the transport adapter has verified the connected
    /// peer's OS process identity against the active Supervisor binding.
    pub fn after_peer_authentication(
        identity: AcquisitionSessionIdentity,
    ) -> Result<Self, AcquisitionBindingError> {
        if !valid_token(&identity.station_id)
            || !valid_token(&identity.artifact_id)
            || !valid_token(&identity.worker_id)
            || !valid_token(&identity.driver_instance_id)
            || !valid_token(&identity.worker_session_id)
            || identity.generation == 0
            || identity.worker_epoch == 0
        {
            return Err(AcquisitionBindingError::InvalidIdentity);
        }
        Ok(Self { identity })
    }

    /// Enforce the full Station Artifact + Worker process session fence before
    /// a request can reach a protocol adapter.
    pub fn validate_request(
        &self,
        request: &AcquisitionReadRequest,
    ) -> Result<(), AcquisitionBindingError> {
        request
            .validate()
            .map_err(AcquisitionBindingError::Contract)?;

        let identity = &self.identity;
        if request.station_id != identity.station_id
            || request.artifact_id != identity.artifact_id
            || request.generation != identity.generation
            || request.worker_id != identity.worker_id
            || request.driver_instance_id != identity.driver_instance_id
            || request.worker_epoch != identity.worker_epoch
            || request.worker_session_id != identity.worker_session_id
        {
            return Err(AcquisitionBindingError::SessionIdentityMismatch);
        }
        Ok(())
    }

    /// A result is admitted only against the exact request already accepted
    /// for this authenticated session. The contract validator checks task,
    /// sequence, correlation, Point bindings, timestamps and result shape.
    pub fn validate_result(
        &self,
        request: &AcquisitionReadRequest,
        result: &AcquisitionReadResult,
    ) -> Result<(), AcquisitionBindingError> {
        self.validate_request(request)?;
        result
            .validate_for(request)
            .map_err(|_| AcquisitionBindingError::ResultDoesNotMatchRequest)?;
        if result.station_id != self.identity.station_id
            || result.artifact_id != self.identity.artifact_id
            || result.generation != self.identity.generation
            || result.worker_id != self.identity.worker_id
            || result.driver_instance_id != self.identity.driver_instance_id
            || result.worker_epoch != self.identity.worker_epoch
            || result.worker_session_id != self.identity.worker_session_id
        {
            return Err(AcquisitionBindingError::SessionIdentityMismatch);
        }
        Ok(())
    }

    pub fn identity(&self) -> &AcquisitionSessionIdentity {
        &self.identity
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acquisition_contract::tests::{request, success_result};

    fn binding() -> AuthenticatedAcquisitionBinding {
        let request = request();
        AuthenticatedAcquisitionBinding::after_peer_authentication(
            AcquisitionSessionIdentity {
                station_id: request.station_id,
                artifact_id: request.artifact_id,
                generation: request.generation,
                worker_id: request.worker_id,
                driver_instance_id: request.driver_instance_id,
                worker_epoch: request.worker_epoch,
                worker_session_id: request.worker_session_id,
            },
        )
        .unwrap()
    }

    #[test]
    fn exact_authenticated_session_admits_request_and_matching_result() {
        let binding = binding();
        let request = request();
        binding.validate_request(&request).unwrap();
        let result = success_result(&request);
        binding.validate_result(&request, &result).unwrap();
    }

    #[test]
    fn stale_artifact_generation_is_rejected_before_dispatch() {
        let binding = binding();
        let mut request = request();
        request.generation += 1;
        assert_eq!(
            binding.validate_request(&request),
            Err(AcquisitionBindingError::SessionIdentityMismatch)
        );
    }

    #[test]
    fn wrong_worker_epoch_or_session_is_rejected() {
        let binding = binding();
        let mut wrong_epoch = request();
        wrong_epoch.worker_epoch += 1;
        assert_eq!(
            binding.validate_request(&wrong_epoch),
            Err(AcquisitionBindingError::SessionIdentityMismatch)
        );

        let mut wrong_session = request();
        wrong_session.worker_session_id.push_str("-old");
        assert_eq!(
            binding.validate_request(&wrong_session),
            Err(AcquisitionBindingError::SessionIdentityMismatch)
        );
    }

    #[test]
    fn wrong_worker_and_driver_are_rejected() {
        let binding = binding();
        let mut wrong_worker = request();
        wrong_worker.worker_id.push_str("-other");
        assert_eq!(
            binding.validate_request(&wrong_worker),
            Err(AcquisitionBindingError::SessionIdentityMismatch)
        );

        let mut wrong_driver = request();
        wrong_driver.driver_instance_id.push_str("-other");
        assert_eq!(
            binding.validate_request(&wrong_driver),
            Err(AcquisitionBindingError::SessionIdentityMismatch)
        );
    }

    #[test]
    fn mismatched_result_is_rejected_even_when_session_is_current() {
        let binding = binding();
        let request = request();
        let mut result = success_result(&request);
        result.correlation_id += 1;
        assert_eq!(
            binding.validate_result(&request, &result),
            Err(AcquisitionBindingError::ResultDoesNotMatchRequest)
        );
    }

    #[test]
    fn invalid_session_identity_cannot_be_constructed() {
        let mut request = request();
        request.worker_epoch = 0;
        assert_eq!(
            AuthenticatedAcquisitionBinding::after_peer_authentication(
                AcquisitionSessionIdentity {
                    station_id: request.station_id,
                    artifact_id: request.artifact_id,
                    generation: request.generation,
                    worker_id: request.worker_id,
                    driver_instance_id: request.driver_instance_id,
                    worker_epoch: request.worker_epoch,
                    worker_session_id: request.worker_session_id,
                }
            ),
            Err(AcquisitionBindingError::InvalidIdentity)
        );
    }
}
