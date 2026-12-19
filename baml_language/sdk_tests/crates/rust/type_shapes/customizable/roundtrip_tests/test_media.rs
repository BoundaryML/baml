use baml_sdk::media::{
    Media, return_audio_sync, return_image_sync, return_pdf_sync, return_video_sync,
    round_trip_audio_sync, round_trip_image_sync, round_trip_media_sync, round_trip_pdf_sync,
    round_trip_video_sync,
};

const URL: &str = "https://example.com/asset";

#[test]
fn test_media_return_image() {
    return_image_sync(URL.to_string(), None).unwrap();
}

#[test]
fn test_media_return_audio() {
    return_audio_sync(URL.to_string(), None).unwrap();
}

#[test]
fn test_media_return_video() {
    return_video_sync(URL.to_string(), None).unwrap();
}

#[test]
fn test_media_return_pdf() {
    return_pdf_sync(URL.to_string(), None).unwrap();
}

#[test]
fn test_media_round_trip_image() {
    let img = return_image_sync(URL.to_string(), None).unwrap();
    round_trip_image_sync(img).unwrap();
}

#[test]
fn test_media_round_trip_audio() {
    let aud = return_audio_sync(URL.to_string(), None).unwrap();
    round_trip_audio_sync(aud).unwrap();
}

#[test]
fn test_media_round_trip_video() {
    let vid = return_video_sync(URL.to_string(), None).unwrap();
    round_trip_video_sync(vid).unwrap();
}

#[test]
fn test_media_round_trip_pdf() {
    let pdf = return_pdf_sync(URL.to_string(), None).unwrap();
    round_trip_pdf_sync(pdf).unwrap();
}

#[test]
fn test_media_round_trip_media() {
    let m = Media {
        image_field: return_image_sync(URL.to_string(), None).unwrap(),
        audio_field: return_audio_sync(URL.to_string(), None).unwrap(),
        video_field: return_video_sync(URL.to_string(), None).unwrap(),
        pdf_field: return_pdf_sync(URL.to_string(), None).unwrap(),
    };
    round_trip_media_sync(m).unwrap();
}
