use serde::{Serialize, Serializer};
use std::fmt;

macro_rules! error_codes {
    ($($name:ident = $code:literal, $hint:literal;)+) => {
        /// Every error this server can answer. An [`Error`] is only built from one of these, so
        /// `ce://guide/codes`, written from this list, is always complete.
        ///
        /// Serialized as its snake_case text.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum ErrorCode {
            $($name,)+
        }
        impl ErrorCode {
            pub const ALL: &'static [Self] = &[$(Self::$name,)+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$name => $code,)+
                }
            }

            /// What to do about it.
            pub const fn hint(self) -> &'static str {
                match self {
                    $(Self::$name => $hint,)+
                }
            }
        }
    };
}

error_codes! {
    ApplicationNotReady = "application_not_ready",
        "Call ce_session_start first and keep its application.$object handle, or use offline ce_xef_* tools on a .XEF/.ZEF file.";
    InvalidHandle = "invalid_handle",
        "Check active handles with ce_objects or start a new session with ce_session_start.";
    OperationBlocked = "operation_blocked",
        "Check ce_info.execution_policy or ce_api_describe for the required startup CE_MCP_ALLOW_* environment variable.";
    ApiNotFound = "api_not_found",
        "Search valid API IDs with ce_api_search (format: library.interface.member:method|get|put).";
    InterfaceNotFound = "interface_not_found",
        "List interfaces with ce_catalog_list(section='interfaces').";
    EnumNotFound = "enum_not_found",
        "List enumerations with ce_catalog_list(section='enumerations').";
    ClassNotFound = "class_not_found",
        "List coclasses with ce_catalog_list(section='coclasses').";
    InvalidArguments = "invalid_arguments",
        "Check parameter names and types with ce_api_describe or inspect the project first.";
    UnsupportedOperation = "unsupported_operation",
        "Inspect ce_api_describe for the operation's invocation requirements or use an offline ce_xef_* tool.";
    UnsupportedVersion = "unsupported_version",
        "Run ce_info or pass --ce-version auto to select a supported Control Expert profile.";
    InvalidXef = "invalid_xef",
        "Ensure the file is a valid Control Expert XML export (.XEF, .ZEF, .XFM, .XSY, .XVM, .XDD, .XDB, .XST, .XBD, .XLD).";
    InvalidXfm = "invalid_xfm",
        "Ensure the file is a valid Control Expert XML export (.XEF, .ZEF, .XFM, .XSY, .XVM, .XDD, .XDB, .XST, .XBD, .XLD).";
    InvalidCatalog = "invalid_catalog",
        "The embedded API catalog failed integrity checks; reinstall or rebuild the MCP binary.";
    ProtectedPath = "protected_path",
        "Choose a destination path outside the Control Expert installation folder and any --protect directory (and inside --allow-root if configured).";
    ReadOnlyMode = "read_only_mode",
        "The server was started with --read-only / CE_MCP_READ_ONLY=1; restart without read-only mode to allow mutations or disk writes.";
    OverwriteRefused = "overwrite_refused",
        "The destination file already exists; choose a new path or pass overwrite=true explicitly to replace it.";
    FileError = "file_error",
        "Verify the file path exists, is readable/writable by the current user, and is not locked by Control Expert.";
    SectionNotFound = "section_not_found",
        "List available sections with ce_xef_sections before calling ce_xef_section_read.";
    ScreenNotFound = "screen_not_found",
        "List available operator screens with ce_screens_inspect before calling ce_screens_render.";
    XsdValidationFailed = "xsd_validation_failed",
        "Inspect the XSD diagnostics returned in the error or report, or run ce_xef_validate for fast static checks.";
    XsdTimeout = "xsd_timeout",
        "XSD validation exceeded CE_XSD_TIMEOUT_SECS; increase the timeout or validate a smaller export.";
    ValidationFailed = "validation_failed",
        "Review validation_diff in error details, fix the reported diagnostics, or pass dry_run=true to preview changes.";
    RenderError = "render_error",
        "Inspect screen bounds and object coordinates with ce_screens_inspect; oversized canvases cannot be rasterized.";
    NotScreensOnly = "not_screens_only",
        "ce_screens_import only replaces top-level functional modules that contain exclusively operator screens; inspect the module with ce_screens_export.";
    ComError = "com_error",
        "Inspect hresult and details; verify Control Expert state with ce_runtime_status or ce_probe.";
    ComTimeout = "com_timeout",
        "The COM call exceeded CE_COM_TIMEOUT; check ce_runtime_status and Control Expert for modal dialogs before starting a new session.";
    RuntimeWedged = "runtime_wedged",
        "The previous COM STA worker hung and was abandoned; query ce_runtime_status and restart the session with ce_session_start.";
    ControlExpertDisconnected = "control_expert_disconnected",
        "The Control Expert COM server disconnected or exited; all previous handles were cleared. Call ce_session_start to start a fresh session.";
    OfflineMode = "offline_mode",
        "COM tools are unavailable under --profile offline; restart with --profile full or use offline ce_xef_* tools.";
    Cancelled = "cancelled",
        "The operation was cancelled by the MCP client before completion.";
    InternalError = "internal_error",
        "An unexpected internal error occurred; check stderr diagnostics and retry.";
    UnexpectedResult = "unexpected_result",
        "Control Expert returned an unexpected COM value; inspect the object state with ce_project_info or ce_api_call.";
    VariableInUse = "variable_in_use",
        "List its uses with ce_xef_cross_references or ce_xef_rename_preview, remove them first, or pass force=true.";
    TypeInUse = "type_in_use",
        "Change the type of the variables and fields that use it first, or pass force=true.";
    VerificationFailed = "verification_failed",
        "The written copy could not be read back, so nothing was replaced; review the edit with dry_run=true.";
    FileTooLarge = "file_too_large",
        "The file is over the size this server reads; export only the module or section you need.";
    SchemaNotFound = "schema_not_found",
        "Pass schema_dir with the SrcXmlSchema folder of the installed Control Expert, and check that the file type has an official schema.";
    InstallationNotFound = "installation_not_found",
        "Check the Control Expert installation with ce_probe, or use the offline ce_xef_* tools.";
    VersionMismatch = "version_mismatch",
        "Start the server with the --ce-version of the installed Control Expert (see ce_probe), or with auto.";
    UnsupportedPlatform = "unsupported_platform",
        "Use the offline ce_xef_* tools; Control Expert automation only runs on Windows.";
    HeadlessRequired = "headless_required",
        "Close the visible Control Expert window or start a new session with ce_session_start; use ce_viewer_open to watch it.";
    ObjectLimit = "object_limit",
        "Release handles with ce_object_release, or all of them with ce_reset.";
    InvalidResult = "invalid_result",
        "Control Expert answered something unexpected; check ce_runtime_status before repeating the call.";
    NullInterface = "null_interface",
        "The object does not offer that interface; list the valid ones with ce_interface_describe.";
    ResultTooLarge = "result_too_large",
        "Ask for a smaller part of the collection, for example item by item.";
    ResultTooDeep = "result_too_deep",
        "Ask for the inner objects one by one instead of the whole structure.";
    AllocationFailed = "allocation_failed",
        "Windows could not reserve memory for the call; release handles with ce_reset and send less data.";
    RestoreSkipped = "restore_skipped",
        "Open the project in Control Expert, delete what is left of the module and import the backup_path file.";
    RuntimeUnavailable = "runtime_unavailable",
        "Check ce_runtime_status; if the worker is stopped, restart the MCP server.";
    RuntimeStartFailed = "runtime_start_failed",
        "Restart the MCP server and review its stderr diagnostics; the offline ce_xef_* tools do not need this.";
    RuntimeShuttingDown = "runtime_shutting_down",
        "The server is closing; reconnect and start a new session.";
    RuntimeShutdownFailed = "runtime_shutdown_failed",
        "Review the stderr diagnostics and check that no Control Expert process was left open.";
    RuntimeShutdownTimeout = "runtime_shutdown_timeout",
        "A Control Expert call was still running at shutdown; check that no process was left open.";
}

impl Serialize for ErrorCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl PartialEq<&str> for ErrorCode {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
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
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<Box<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hresult: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

impl Error {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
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
        Self::new(ErrorCode::InvalidArguments, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::UnsupportedOperation, message)
    }

    pub fn protected(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::ProtectedPath, message)
    }

    pub fn read_only(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::ReadOnlyMode, message)
    }

    pub fn overwrite_refused(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::OverwriteRefused, message)
    }

    pub fn offline(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::OfflineMode, message)
    }

    /// Add recovery guidance without changing the original COM error or
    /// claiming to know why the external server failed to start.
    #[cfg(any(windows, test))]
    pub(crate) fn with_activation_guidance(mut self) -> Self {
        let server_failed = self.code == ErrorCode::ComError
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

#[cfg(windows)]
impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        let mut error = Self::new(ErrorCode::ComError, e.message());
        error.hresult = Some(format!("0x{:08X}", e.code().0 as u32));
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_error_code_is_unique_and_says_what_to_do() {
        let mut seen = std::collections::HashSet::new();
        for &code in ErrorCode::ALL {
            assert!(seen.insert(code.as_str()), "{code} is repeated");
            assert!(code.hint().len() > 20, "{code} has no useful hint");
            let err = Error::new(code, "boom");
            assert_eq!(err.hint.as_deref(), Some(code.hint()));
            assert_eq!(serde_json::to_value(&err).unwrap()["code"], code.as_str());
        }
    }

    #[test]
    fn activation_guidance_recognizes_nested_server_failure_and_preserves_evidence() {
        let mut error = Error::new(ErrorCode::ComError, "Exception occurred.");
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
        let mut error = Error::new(ErrorCode::ComError, "Server execution failed");
        error.hresult = Some("0x80080005".into());
        let error = error.with_activation_guidance();
        assert_eq!(
            error.details.unwrap()["activation_diagnostic"]["code"],
            "com_server_start_failed"
        );
    }

    #[test]
    fn unrelated_errors_do_not_get_activation_guidance() {
        for code in [ErrorCode::ComError, ErrorCode::InvalidArguments] {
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
