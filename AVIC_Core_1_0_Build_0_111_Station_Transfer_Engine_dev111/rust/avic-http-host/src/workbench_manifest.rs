//! Read-only capability manifest for the HTML5 Engineering Workbench.
//!
//! This is deliberately descriptive: a capability marked as legacy or
//! not-migrated is not silently routed through Python by the Rust Host.

use axum::{routing::get, Json, Router};
use serde::Serialize;

#[derive(Serialize)]
struct WorkbenchManifest {
    schema_version: u16,
    product: &'static str,
    workbench_client: &'static str,
    api_base: &'static str,
    python_fallback: bool,
    capabilities: Vec<Capability>,
}

#[derive(Serialize)]
struct Capability {
    id: &'static str,
    status: &'static str,
    owner: &'static str,
    note: &'static str,
}

fn manifest_data() -> WorkbenchManifest {
    WorkbenchManifest {
        schema_version: 1,
        product: "AVIC",
        workbench_client: "html5",
        api_base: "/api/v1",
        python_fallback: false,
        capabilities: vec![
            Capability {
                id: "static_workbench_shell",
                status: "implemented",
                owner: "rust_http_host",
                note: "Rust serves the existing HTML/CSS/JavaScript assets",
            },
            Capability {
                id: "health",
                status: "implemented",
                owner: "rust_http_host",
                note: "Read-only Host liveness endpoint",
            },
            Capability {
                id: "identity_and_sessions",
                status: "partial",
                owner: "rust_security_store",
                note: "Persistent verifier exists; login, logout and browser session issuance remain open",
            },
            Capability {
                id: "engineering_tree",
                status: "not_migrated",
                owner: "legacy_python",
                note: "Keep the legacy service during parity migration; Rust API is not available yet",
            },
            Capability {
                id: "drivers_and_discovery",
                status: "not_migrated",
                owner: "legacy_python_and_c_workers",
                note: "C Worker acquisition migration and Rust engineering API integration remain open",
            },
            Capability {
                id: "fbd_authoring",
                status: "not_migrated",
                owner: "legacy_python",
                note: "Rust Station Runtime primitives do not yet provide the complete authoring API",
            },
            Capability {
                id: "alarms_history_schedules",
                status: "not_migrated",
                owner: "legacy_python",
                note: "Domain services and read/write API parity remain open",
            },
            Capability {
                id: "graphics_and_web_pages",
                status: "not_migrated",
                owner: "legacy_python",
                note: "HTML editors exist; Rust persistence, bindings and publication APIs remain open",
            },
            Capability {
                id: "commands_and_control",
                status: "not_migrated",
                owner: "rust_core_migration",
                note: "Expose only through the Rust Command Engine after authority, lease, arbitration and readback gates",
            },
        ],
    }
}

async fn manifest() -> Json<WorkbenchManifest> {
    Json(manifest_data())
}

pub fn router() -> Router {
    Router::new().route("/workbench/manifest", get(manifest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn manifest_is_explicit_about_html_client_and_python_fallback() {
        let Json(value) = manifest().await;
        let json = serde_json::to_value(value).unwrap();
        assert_eq!(json["schema_version"], 1);
        assert_eq!(json["workbench_client"], "html5");
        assert_eq!(json["api_base"], "/api/v1");
        assert_eq!(json["python_fallback"], false);
    }

    #[tokio::test]
    async fn unfinished_domains_are_never_reported_as_migrated() {
        let Json(value) = manifest().await;
        let json = serde_json::to_value(value).unwrap();
        let capabilities = json["capabilities"].as_array().unwrap();
        for id in [
            "engineering_tree",
            "drivers_and_discovery",
            "fbd_authoring",
            "alarms_history_schedules",
            "graphics_and_web_pages",
            "commands_and_control",
        ] {
            let capability = capabilities
                .iter()
                .find(|item| item["id"] == id)
                .expect("capability must be declared");
            assert_eq!(capability["status"], "not_migrated", "{id}");
        }
    }
}
