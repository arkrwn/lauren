//! Policy for experimental local tools. Nothing here launches a process.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Backend {
    Srt,
    Bubblewrap,
    CloudContainer,
    LocalContainer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Denial {
    Disabled,
    ApprovalMismatch,
    IsolationUnverified,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Operation {
    Code,
    Computer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Request<'a> {
    pub(crate) profile: &'a str,
    pub(crate) backend: Backend,
    pub(crate) operation: Operation,
    // Complete reviewed request plus immutable backend image/config digest.
    pub(crate) digest: [u8; 32],
}

/// Compare already-authenticated internal records before dispatch. This is not
/// an authentication, consent, replay-prevention, or sandbox mechanism.
/// Only an operator-bound approval store and a trusted isolation verifier may
/// supply the last two arguments. Never deserialize them from user messages.
pub(crate) fn authorize(
    configured: Option<Backend>,
    request: &Request<'_>,
    approved: &Request<'_>,
    verified: &Request<'_>,
) -> Result<(), Denial> {
    if configured != Some(request.backend) {
        return Err(Denial::Disabled);
    }
    if request != approved {
        return Err(Denial::ApprovalMismatch);
    }
    if request != verified {
        return Err(Denial::IsolationUnverified);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_by_default_even_for_approved_bounded_request() {
        let request = Request {
            profile: "test",
            backend: Backend::Bubblewrap,
            operation: Operation::Code,
            digest: [1; 32],
        };
        assert_eq!(
            authorize(None, &request, &request, &request),
            Err(Denial::Disabled)
        );
    }

    #[test]
    fn approving_different_profile_operation_backend_or_payload_cannot_dispatch() {
        let request = Request {
            profile: "test",
            backend: Backend::Bubblewrap,
            operation: Operation::Code,
            digest: [1; 32],
        };
        let variants = [
            Request {
                profile: "other",
                ..request
            },
            Request {
                digest: [2; 32],
                ..request
            },
            Request {
                operation: Operation::Computer,
                ..request
            },
            Request {
                backend: Backend::Srt,
                ..request
            },
            Request {
                backend: Backend::CloudContainer,
                ..request
            },
            Request {
                backend: Backend::LocalContainer,
                ..request
            },
        ];
        for mismatch in variants {
            assert_eq!(
                authorize(Some(Backend::Bubblewrap), &request, &mismatch, &request),
                Err(Denial::ApprovalMismatch)
            );
        }
    }

    #[test]
    fn never_falls_back_to_other_backend_even_if_isolation_passed_there() {
        let request = Request {
            profile: "test",
            backend: Backend::Bubblewrap,
            operation: Operation::Computer,
            digest: [1; 32],
        };
        let wrong_probe = Request {
            backend: Backend::LocalContainer,
            ..request
        };
        assert_eq!(
            authorize(Some(Backend::Bubblewrap), &request, &request, &wrong_probe),
            Err(Denial::IsolationUnverified)
        );
        assert_eq!(
            authorize(Some(Backend::Bubblewrap), &request, &request, &request),
            Ok(())
        );
    }
}
