
import pytest

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.baml import BamlError
from baml_sdk.baml.errors import Io
from baml_sdk.media import (
    Image as LabelledImage,
    Media,
    return_image_sync,
    return_audio_sync,
    return_video_sync,
    return_pdf_sync,
    round_trip_image_sync,
    round_trip_audio_sync,
    round_trip_video_sync,
    round_trip_pdf_sync,
    round_trip_all_media_sync,
    round_trip_media_sync,
    round_trip_media_or_image_class_sync,
    round_trip_optional_image_list_sync,
    image_mime_type_sync,
)
from baml_sdk.baml.media import Audio, Image, Pdf, Video

URL = "https://example.com/asset"
PNG_B64 = "iVBORw0KGgo="


def test_media_return_image():
    assert return_image_sync(url=URL, mime=None) is not None


def test_media_return_audio():
    assert return_audio_sync(url=URL, mime=None) is not None


def test_media_return_video():
    assert return_video_sync(url=URL, mime=None) is not None


def test_media_return_pdf():
    assert return_pdf_sync(url=URL, mime=None) is not None


def test_media_round_trip_image():
    img = return_image_sync(url=URL, mime=None)
    assert round_trip_image_sync(x=img) is not None


def test_media_round_trip_audio():
    aud = return_audio_sync(url=URL, mime=None)
    assert round_trip_audio_sync(x=aud) is not None


def test_media_round_trip_video():
    vid = return_video_sync(url=URL, mime=None)
    assert round_trip_video_sync(x=vid) is not None


def test_media_round_trip_pdf():
    pdf = return_pdf_sync(url=URL, mime=None)
    assert round_trip_pdf_sync(x=pdf) is not None


def test_media_round_trip_media():
    m = Media(
        image_field=return_image_sync(url=URL, mime=None),
        audio_field=return_audio_sync(url=URL, mime=None),
        video_field=return_video_sync(url=URL, mime=None),
        pdf_field=return_pdf_sync(url=URL, mime=None),
    )
    assert round_trip_media_sync(m=m) is not None


def test_media_round_trip_all_media():
    sent = [
        (Image, return_image_sync(url=URL, mime=None)),
        (Audio, return_audio_sync(url=URL, mime=None)),
        (Video, return_video_sync(url=URL, mime=None)),
        (Pdf, return_pdf_sync(url=URL, mime=None)),
    ]
    for kind, value in sent:
        returned = round_trip_all_media_sync(x=value)
        assert type(returned) is kind
        assert returned.url() == URL


def test_media_round_trip_media_or_image_class():
    media = round_trip_media_or_image_class_sync(x=return_image_sync(url=URL, mime=None))
    assert type(media) is Image
    assert media.url() == URL

    labelled = LabelledImage(label="cover")
    returned = round_trip_media_or_image_class_sync(x=labelled)
    assert type(returned) is LabelledImage
    assert returned == labelled


def test_host_created_media_round_trips_through_optional_list():
    image = Image.from_base64(PNG_B64, "image/png")

    assert image_mime_type_sync(x=image) == "image/png"

    nonempty = round_trip_optional_image_list_sync(x=[image])
    assert nonempty is not None
    assert len(nonempty) == 1
    assert nonempty[0].mime_type() == "image/png"

    assert round_trip_optional_image_list_sync(x=[]) == []
    assert round_trip_optional_image_list_sync(x=None) is None


def test_host_from_file_reads_now_and_keeps_the_base_name(tmp_path):
    path = tmp_path / "scan.pdf"
    path.write_bytes(b"%PDF-1.7")
    pdf = Pdf.from_file(str(path))
    path.unlink()
    assert pdf.name() == "scan.pdf"
    assert pdf.mime_type() == "application/pdf"
    assert pdf.url() is None

    assert round_trip_pdf_sync(x=pdf).name() == "scan.pdf"

    with pytest.raises(BamlError) as exc_info:
        Pdf.from_file(str(path))
    assert isinstance(exc_info.value.value, Io)
