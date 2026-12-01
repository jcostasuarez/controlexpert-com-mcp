use serde::Serialize;
use std::fmt;

/// Typed error codes with exhaustive actionable recovery hints.
///
/// Serialized as snake_case strings inside [`Error::code`] for full wire
/// compatibility with existing JSON-RPC / MCP clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    ApplicationNotReady,
    InvalidHandle,
    OperationBlocked,
    ApiNotFound,
    InterfaceNotFound,
    EnumNotFound,
    ClassNotFound,
    InvalidArguments,
    UnsupportedOperation,
    UnsupportedVersion,
    InvalidXef,
    InvalidXfm,
    InvalidCatalog,
    ProtectedPath,
    ReadOnlyMode,
    OverwriteRefused,
    FileError,
    SectionNotFound,
    ScreenNotFound,
    XsdValidationFailed,
    XsdTimeout,
    ValidationFailed,
    RenderError,
    NotScreensOnly,
    ComError,
    ComTimeout,
    RuntimeWedged,
    ControlExpertDisconnected,
    OfflineMode,
    Cancelled,
    InternalError,
    UnexpectedResult,
}

impl ErrorCode {
    pub const ALL: &'static [Self] = &[
        Self::ApplicationNotReady,
        Self::InvalidHandle,
        Self::OperationBlocked,
        Self::ApiNotFound,
        Self::InterfaceNotFound,
        Self::EnumNotFound,
        Self::ClassNotFound,
        Self::InvalidArguments,
        Self::UnsupportedOperation,
        Self::UnsupportedVersion,
        Self::InvalidXef,
        Self::InvalidXfm,
        Self::InvalidCatalog,
        Self::ProtectedPath,
        Self::ReadOnlyMode,
        Self::OverwriteRefused,
        Self::FileError,
        Self::SectionNotFound,
        Self::ScreenNotFound,
        Self::XsdValidationFailed,
        Self::XsdTimeout,
        Self::ValidationFailed,
        Self::RenderError,
        Self::NotScreensOnly,
        Self::ComError,
        Self::ComTimeout,
        Self::RuntimeWedged,
        Self::ControlExpertDisconnected,
        Self::OfflineMode,
        Self::Cancelled,
        Self::InternalError,
        Self::UnexpectedResult,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ApplicationNotReady => "application_not_ready",
            Self::InvalidHandle => "invalid_handle",
            Self::OperationBlocked => "operation_blocked",
            Self::ApiNotFound => "api_not_found",
            Self::InterfaceNotFound => "interface_not_found",
            Self::EnumNotFound => "enum_not_found",
            Self::ClassNotFound => "class_not_found",
            Self::InvalidArguments => "invalid_arguments",
            Self::UnsupportedOperation => "unsupported_operation",
            Self::UnsupportedVersion => "unsupported_version",
            Self::InvalidXef => "invalid_xef",
            Self::InvalidXfm => "invalid_xfm",
            Self::InvalidCatalog => "invalid_catalog",
            Self::ProtectedPath => "protected_path",
            Self::ReadOnlyMode => "read_only_mode",
            Self::OverwriteRefused => "overwrite_refused",
            Self::FileError => "file_error",
            Self::SectionNotFound => "section_not_found",
            Self::ScreenNotFound => "screen_not_found",
            Self::XsdValidationFailed => "xsd_validation_failed",
            Self::XsdTimeout => "xsd_timeout",
            Self::ValidationFailed => "validation_failed",
            Self::RenderError => "render_error",
            Self::NotScreensOnly => "not_screens_only",
            Self::ComError => "com_error",
            Self::ComTimeout => "com_timeout",
            Self::RuntimeWedged => "runtime_wedged",
            Self::ControlExpertDisconnected => "control_expert_disconnected",
            Self::OfflineMode => "offline_mode",
            Self::Cancelled => "cancelled",
            Self::InternalError => "internal_error",
            Self::UnexpectedResult => "unexpected_result",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "application_not_ready" => Some(Self::ApplicationNotReady),
            "invalid_handle" => Some(Self::InvalidHandle),
            "operation_blocked" => Some(Self::OperationBlocked),
            "api_not_found" => Some(Self::ApiNotFound),
            "interface_not_found" => Some(Self::InterfaceNotFound),
            "enum_not_found" => Some(Self::EnumNotFound),
            "class_not_found" => Some(Self::ClassNotFound),
            "invalid_arguments" => Some(Self::InvalidArguments),
            "unsupported_operation" => Some(Self::UnsupportedOperation),
            "unsupported_version" => Some(Self::UnsupportedVersion),
            "invalid_xef" => Some(Self::InvalidXef),
            "invalid_xfm" => Some(Self::InvalidXfm),
            "invalid_catalog" => Some(Self::InvalidCatalog),
            "protected_path" => Some(Self::ProtectedPath),
            "read_only_mode" => Some(Self::ReadOnlyMode),
            "overwrite_refused" => Some(Self::OverwriteRefused),
            "file_error" => Some(Self::FileError),
            "section_not_found" => Some(Self::SectionNotFound),
            "screen_not_found" => Some(Self::ScreenNotFound),
            "xsd_validation_failed" => Some(Self::XsdValidationFailed),
            "xsd_timeout" => Some(Self::XsdTimeout),
            "validation_failed" => Some(Self::ValidationFailed),
            "render_error" => Some(Self::RenderError),
            "not_screens_only" => Some(Self::NotScreensOnly),
            "com_error" => Some(Self::ComError),
            "com_timeout" => Some(Self::ComTimeout),
            "runtime_wedged" => Some(Self::RuntimeWedged),
            "control_expert_disconnected" => Some(Self::ControlExpertDisconnected),
            "offline_mode" => Some(Self::OfflineMode),
            "cancelled" => Some(Self::Cancelled),
            "internal_error" => Some(Self::InternalError),
            "unexpected_result" => Some(Self::UnexpectedResult),
            _ => None,
        }
    }

    pub const fn hint(self) -> &'static str {
        match self {
            Self::ApplicationNotReady => {
                "Call ce_session_start first and keep its application.$object handle, or use offline ce_xef_* tools on a .XEF/.ZEF file."
            }
            Self::InvalidHandle => {
                "Check active handles with ce_objects or start a new session with ce_session_start."
            }
            Self::OperationBlocked => {
                "Check ce_info.execution_policy or ce_api_describe for the required startup CE_MCP_ALLOW_* environment variable."
            }
            Self::ApiNotFound => {
                "Search valid API IDs with ce_api_search (format: library.interface.member:method|get|put)."
            }
            Self::InterfaceNotFound => {
                "List interfaces with ce_catalog_list(section='interfaces')."
            }
            Self::EnumNotFound => "List enumerations with ce_catalog_list(section='enumerations').",
            Self::ClassNotFound => "List coclasses with ce_catalog_list(section='coclasses').",
            Self::InvalidArguments => {
                "Check parameter names and types with ce_api_describe or inspect the project first."
            }
            Self::UnsupportedOperation => {
                "Inspect ce_api_describe for the operation's invocation requirements or use an offline ce_xef_* tool."
            }
            Self::UnsupportedVersion => {
                "Run ce_info or pass --ce-version auto to select a supported Control Expert profile."
            }
            Self::InvalidXef | Self::InvalidXfm => {
                "Ensure the file is a valid Control Expert XML export (.XEF, .ZEF, .XFM, .XSY, .XVM, .XDD, .XDB, .XST, .XBD, .XLD)."
            }
            Self::InvalidCatalog => {
                "The embedded API catalog failed integrity checks; reinstall or rebuild the MCP binary."
            }
            Self::ProtectedPath => {
                "Choose a destination path outside the Control Expert installation folder and any --protect directory (and inside --allow-root if configured)."
            }
            Self::ReadOnlyMode => {
                "The server was started with --read-only / CE_MCP_READ_ONLY=1; restart without read-only mode to allow mutations or disk writes."
            }
            Self::OverwriteRefused => {
                "The destination file already exists; choose a new path or pass overwrite=true explicitly to replace it."
            }
            Self::FileError => {
                "Verify the file path exists, is readable/writable by the current user, and is not locked by Control Expert."
            }
            Self::SectionNotFound => {
                "List available sections with ce_xef_sections before calling ce_xef_section_read."
            }
            Self::ScreenNotFound => {
                "List available operator screens with ce_screens_inspect before calling ce_screens_render."
            }
            Self::XsdValidationFailed => {
                "Inspect the XSD diagnostics returned in the error or report, or run ce_xef_validate for fast static checks."
            }
            Self::XsdTimeout => {
                "XSD validation exceeded CE_XSD_TIMEOUT_SECS; increase the timeout or validate a smaller export."
            }
            Self::ValidationFailed => {
                "Review validation_diff in error details, fix the reported diagnostics, or pass dry_run=true to preview changes."
            }
            Self::RenderError => {
                "Inspect screen bounds and object coordinates with ce_screens_inspect; oversized canvases cannot be rasterized."
            }
            Self::NotScreensOnly => {
                "ce_screens_import only replaces top-level functional modules that contain exclusively operator screens; inspect the module with ce_screens_export."
            }
            Self::ComError => {
                "Inspect hresult and details; verify Control Expert state with ce_runtime_status or ce_probe."
            }
            Self::ComTimeout => {
                "The COM call exceeded CE_COM_TIMEOUT; check ce_runtime_status and Control Expert for modal dialogs before starting a new session."
            }
            Self::RuntimeWedged => {
                "The previous COM STA worker hung and was abandoned; query ce_runtime_status and restart the session with ce_session_start."
            }
            Self::ControlExpertDisconnected => {
                "The Control Expert COM server disconnected or exited; all previous handles were cleared. Call ce_session_start to start a fresh session."
            }
            Self::OfflineMode => {
                "COM tools are unavailable under --profile offline; restart with --profile full or use offline ce_xef_* tools."
            }
            Self::Cancelled => "The operation was cancelled by the MCP client before completion.",
            Self::InternalError => {
                "An unexpected internal error occurred; check stderr diagnostics and retry."
            }
            Self::UnexpectedResult => {
                "Control Expert returned an unexpected COM value; inspect the object state with ce_project_info or ce_api_call."
            }
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, thiserror::Error)]
#[error("{message}")]
pub struct Error {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<Box<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hresult: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

impl Error {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            hint: default_hint(code).map(Into::into),
            hresult: None,
            details: None,
        }
    }

    pub fn from_code(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code: code.as_str().into(),
            message: message.into(),
            hint: Some(code.hint().into()),
            hresult: None,
            details: None,
        }
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into().into_boxed_str());
        self
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::from_code(ErrorCode::InvalidArguments, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::from_code(ErrorCode::UnsupportedOperation, message)
    }

    pub fn protected(message: impl Into<String>) -> Self {
        Self::from_code(ErrorCode::ProtectedPath, message)
    }

    pub fn read_only(message: impl Into<String>) -> Self {
        Self::from_code(ErrorCode::ReadOnlyMode, message)
    }

    pub fn overwrite_refused(message: impl Into<String>) -> Self {
        Self::from_code(ErrorCode::OverwriteRefused, message)
    }

    pub fn offline(message: impl Into<String>) -> Self {
        Self::from_code(ErrorCode::OfflineMode, message)
    }

    /// Add recovery guidance without changing the original COM error or
    /// claiming to know why the external server failed to start.
    #[cfg(any(windows, test))]
    pub(crate) fn with_activation_guidance(mut self) -> Self {
        let server_failed = self.code == "com_error"
            && (self.hresult.as_deref() == Some("0x80080005")
                || self
                    .details
                    .as_ref()
                    .and_then(|d| d["exception_scode"].as_str())
                    == Some("0x80080005"));
        if !server_failed {
            return self;
        }
        let mut details = match self.details.take() {
            Some(serde_json::Value::Object(fields)) => serde_json::Value::Object(fields),
            None => serde_json::json!({}),
            Some(original) => serde_json::json!({"original_details": original}),
        };
        details["activation_diagnostic"] = serde_json::json!({
            "code": "com_server_start_failed",
            "summary": "The external COM server could not start or register in time. The specific cause is not confirmed.",
            "root_cause_confirmed": false,
            "automatic_retry": false,
            "probe_scope": "ce_probe checks the installation and version of pserver.dll; compatible=true does not guarantee that Control Expert can start.",
            "recovery_steps": [
                "Query ce_runtime_status and wait until active_operation is null; do not start another open while an operation is active.",
                "Open Control Expert Classic manually and wait for its initialization to finish. Review any errors or dialogs it shows; complete the DTM catalog update if it asks for one.",
                "After the manual startup completes, retry the requested open operation once and check the response. A test with Classic already open does not confirm a cold start.",
                "If the manual start works but COM fails, compare the same MCP executable in the usual environment and outside a sandbox, with authorization. A failure in an isolated environment does not prove a damaged installation.",
                "If it persists, review the DistributedCOM events and the local Control Expert logs. Do not change DCOM permissions or terminate processes as automatic recovery."
            ],
            "vendor_reference": "https://www.se.com/au/en/faqs/FAQ000234251/",
            "reference_scope": "Schneider documents a possible 15.1 cause related to DTM catalog initialization; it does not prove that it caused this failure."
        });
        self.details = Some(details);
        self
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn default_hint(code: &str) -> Option<&'static str> {
    ErrorCode::from_code(code).map(ErrorCode::hint)
}

#[cfg(windows)]
impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Self {
            code: ErrorCode::ComError.as_str().into(),
            message: e.message(),
            hint: Some(ErrorCode::ComError.hint().into()),
            hresult: Some(format!("0x{:08X}", e.code().0 as u32)),
            details: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_error_code_round_trips_and_has_actionable_hint() {
        for &code in ErrorCode::ALL {
            let s = code.as_str();
            assert_eq!(ErrorCode::from_code(s), Some(code));
            assert!(!code.hint().trim().is_empty(), "empty hint for {s}");
            assert_eq!(default_hint(s), Some(code.hint()));
            let err = Error::new(s, "boom");
            assert_eq!(err.code, s);
            assert_eq!(err.hint.as_deref(), Some(code.hint()));
        }
        for required in [
            "file_error",
            "section_not_found",
            "screen_not_found",
            "xsd_validation_failed",
            "com_timeout",
            "runtime_wedged",
            "control_expert_disconnected",
            "read_only_mode",
            "overwrite_refused",
        ] {
            assert!(
                default_hint(required).is_some(),
                "missing default_hint for {required}"
            );
        }
    }

    #[test]
    fn activation_guidance_recognizes_nested_server_failure_and_preserves_evidence() {
        let mut error = Error::new("com_error", "Exception occurred.");
        error.hresult = Some("0x80020009".into());
        let original = json!({
            "exception_scode": "0x80080005", "source": "PSBroker.PServerBroker.1",
            "runtime": {"phase": "application_create", "elapsed_ms": 93031}
        });
        error.details = Some(original.clone());
        let error = error.with_activation_guidance();
        assert_eq!(error.code, "com_error");
        assert_eq!(error.hresult.as_deref(), Some("0x80020009"));
        assert_eq!(error.message, "Exception occurred.");
        let details = error.details.unwrap();
        for (key, value) in original.as_object().unwrap() {
            assert_eq!(&details[key], value);
        }
        assert_eq!(details["activation_diagnostic"]["automatic_retry"], false);
        assert_eq!(
            details["activation_diagnostic"]["root_cause_confirmed"],
            false
        );
    }

    #[test]
    fn activation_guidance_handles_direct_hresult_without_details() {
        let mut error = Error::new("com_error", "Server execution failed");
        error.hresult = Some("0x80080005".into());
        let error = error.with_activation_guidance();
        assert_eq!(
            error.details.unwrap()["activation_diagnostic"]["code"],
            "com_server_start_failed"
        );
    }

    #[test]
    fn unrelated_errors_do_not_get_activation_guidance() {
        for code in ["com_error", "invalid_arguments"] {
            let mut error = Error::new(code, "Unrelated error");
            error.hresult = Some("0x80020009".into());
            error.details = Some(json!({"exception_scode": "0x80020005"}));
            let before = serde_json::to_value(&error).unwrap();
            assert_eq!(
                serde_json::to_value(error.with_activation_guidance()).unwrap(),
                before
            );
        }
    }
}
