use btel_core::upload::PrepareUploadsRequest;
use wiremock::Request;

pub(crate) fn prepare_requests(requests: &[Request]) -> Vec<PrepareUploadsRequest> {
    let mut prepares: Vec<PrepareUploadsRequest> = requests
        .iter()
        .filter(|request| {
            request.method == "POST" && request.url.path().ends_with("uploads:prepare")
        })
        .map(|request| serde_json::from_slice(&request.body).unwrap())
        .collect();
    prepares.sort_by_key(|request| request.recording.recording_file_sequence);
    prepares
}
