function classify_media_json_union(value: image | audio | video | pdf) -> string {
    match (value) {
        image => "image",
        audio => "audio",
        video => "video",
        pdf => "pdf",
    }
}

function media_json_union_roundtrips_every_kind() -> string {
    own image_json = baml.json.from(image.from_base64("aGk=", "image/png"));
    own audio_json = baml.json.from(audio.from_base64("aGk=", "audio/mpeg"));
    own video_json = baml.json.from(video.from_base64("aGk=", "video/mp4"));
    own pdf_json = baml.json.from(pdf.from_base64("aGk=", "application/pdf"));

    own image_value = baml.json.to<image | audio | video | pdf>(image_json);
    own audio_value = baml.json.to<image | audio | video | pdf>(audio_json);
    own video_value = baml.json.to<image | audio | video | pdf>(video_json);
    own pdf_value = baml.json.to<image | audio | video | pdf>(pdf_json);

    classify_media_json_union(image_value)
        + ","
        + classify_media_json_union(audio_value)
        + ","
        + classify_media_json_union(video_value)
        + ","
        + classify_media_json_union(pdf_value)
}

function media_json_union_respects_reversed_order() -> string {
    own json = baml.json.from(image.from_base64("aGk=", "image/png"));
    own value = baml.json.to<audio | image>(json);
    match (value) {
        audio => "audio",
        image => "image",
    }
}

function rejects_media_json<T>(json: string) -> bool {
    {
        baml.json.decode<T>(json);
        false
    } catch (e) {
        baml.json.DecodeError => true
    }
}

test "media JSON unions roundtrip every kind" {
    assert.equal(media_json_union_roundtrips_every_kind(), "image,audio,video,pdf")
}

test "media JSON unions respect reversed order" {
    assert.equal(media_json_union_respects_reversed_order(), "image")
}

test "media JSON rejects missing kind" {
    assert.is_true(rejects_media_json<image>(
        "{\"source\":\"base64\",\"value\":\"aGk=\",\"mime\":\"image/png\"}",
    ))
}

test "media JSON rejects mismatched concrete kind" {
    assert.is_true(rejects_media_json<image>(
        "{\"kind\":\"audio\",\"source\":\"base64\",\"value\":\"aGk=\",\"mime\":\"audio/mpeg\"}",
    ))
}

test "media JSON rejects generic kind" {
    assert.is_true(rejects_media_json<image | audio | video | pdf>(
        "{\"kind\":\"media\",\"source\":\"base64\",\"value\":\"aGk=\"}",
    ))
}
