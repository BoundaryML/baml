use std::io;

use btel_bcs::{
    CloudPublisher,
    delivery::{BcsDelivery, DeliveryConfig},
};
use btel_processor::TelemetryRuntime;
use btel_recorder::{ProcessRecording, RecordingId};
use btel_settings::artifact::{ArtifactTelemetry, IngestionSelection};

use super::Delivery;

pub(super) fn destination(
    id: RecordingId,
    policy: Option<&ArtifactTelemetry>,
) -> io::Result<Option<Box<DeliveryConfig>>> {
    let (project, key) = if let Some(policy) = policy {
        match policy
            .select_ingestion_with(|name| std::env::var_os(name))
            .map_err(io::Error::other)?
        {
            IngestionSelection::Embedded(embedded) => {
                (None, Some(embedded.api_key.expose().to_owned()))
            }
            IngestionSelection::Caller { project, api_key } => (project, api_key),
        }
    } else {
        (
            std::env::var("BOUNDARY_PROJECT").ok(),
            std::env::var("BOUNDARY_API_KEY")
                .ok()
                .filter(|value| !value.trim().is_empty()),
        )
    };
    if key.as_deref() == Some(bcs_api::credentials::LOCAL_API_KEY) {
        return Ok(None);
    }
    let endpoint = bcs_api::endpoint(policy.and_then(|policy| policy.api_url.as_deref()))
        .map_err(io::Error::other)?;
    let credential = if let Some(key) = key {
        bcs_api::Secret::new(key)
    } else if let Some(saved) = bcs_api::store(&endpoint).read().map_err(io::Error::other)? {
        saved.refresh_token
    } else {
        return Ok(None);
    };
    let authentication =
        bcs_api::credentials::Authentication::shared(endpoint.as_str(), credential);
    let mut delivery = DeliveryConfig::new(endpoint.as_str().parse().map_err(io::Error::other)?);
    delivery.authorization = Some(bcs_api::credentials::RequestAuthorization {
        authentication,
        target: Some(bcs_api::credentials::Target {
            project,
            ..Default::default()
        }),
    });
    delivery.initial_recording_id = Some(id);
    delivery.terminal_initial_connection = true;
    Ok(Some(Box::new(delivery)))
}

pub(super) fn start(
    id: RecordingId,
    config: DeliveryConfig,
    process: ProcessRecording,
) -> io::Result<(std::sync::Arc<TelemetryRuntime>, Delivery)> {
    let mut delivery = None;
    let runtime = TelemetryRuntime::with_publisher_factory(
        btel_settings::transport::ChunkConfig::default(),
        |control| {
            let sink = BcsDelivery::new(config, move |error| {
                control.fail_export(btel_processor::RuntimeError(error.to_string()));
            })
            .map_err(io::Error::other)?;
            let publisher = CloudPublisher::new(
                id,
                btel_recorder::RecordingConfig::default(),
                btel_bcs::CloudPublisherConfig::default(),
                sink.handle(),
            )
            .map_err(io::Error::other)?
            .with_process(process);
            delivery = Some(sink);
            Ok(publisher)
        },
    )?;
    Ok((
        runtime,
        Delivery::Cloud(delivery.expect("publisher factory ran")),
    ))
}

pub(super) fn wait_for_initial_authorization(delivery: &BcsDelivery) -> io::Result<()> {
    use std::time::{Duration, Instant};

    use btel_bcs::delivery::InitialAuthorization;

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match delivery.initial_authorization() {
            InitialAuthorization::Authorized => return Ok(()),
            InitialAuthorization::Rejected(error) => {
                return Err(io::Error::other(format!(
                    "BCS rejected recording authorization: {error:?}"
                )));
            }
            InitialAuthorization::Failed(error) => return Err(io::Error::other(error)),
            InitialAuthorization::Pending if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => return Err(io::Error::other("timed out authorizing BCS recording")),
        }
    }
}
