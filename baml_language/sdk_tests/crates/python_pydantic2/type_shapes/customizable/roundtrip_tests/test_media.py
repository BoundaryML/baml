"""Roundtrip coverage for `baml_sdk.media`.

Media values can't be hand-built as plain dicts, so each value is sourced
from the matching `return_*` function (which builds it engine-side via
`image.from_url(...)` etc.). The *decode* path yields a
`BamlImage`/`BamlAudio`/… PyO3 object; the *encode* path passes that value
back into a `round_trip_*` function.

Both directions work since 35c: the media PyO3 types are declared
`#[pyclass(module = "baml_bridge.baml_py")]`, so `type(value).__module__`
matches the typemap reverse-map seed `("baml_bridge.baml_py", "BamlImage")`
and `py_type_to_baml_type` resolves the engine FQN on encode. (Before
that fix PyO3 reported `__module__ == "builtins"`, the seed missed, and
re-encode failed with `Unknown class ``— 35b "Bug B".)
"""

import pytest

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk import ListRef
from baml_sdk.baml import BamlError
from baml_sdk.baml.errors import Io
from baml_sdk.media import (
    Image as LabelledImage,
    Media,
    return_image,
    return_audio,
    return_video,
    return_pdf,
    round_trip_image,
    round_trip_audio,
    round_trip_video,
    round_trip_pdf,
    round_trip_all_media,
    round_trip_media,
    round_trip_media_or_image_class,
    round_trip_optional_image_list,
    image_mime_type,
)
from baml_sdk.baml.media import Audio, Image, Pdf, Video

URL = "https://example.com/asset"
PNG_B64 = "iVBORw0KGgo="


# --- decode path (return_*) works -----------------------------------------


async def test_media_return_image():
    assert await return_image(url=URL, mime=None) is not None


async def test_media_return_audio():
    assert await return_audio(url=URL, mime=None) is not None


async def test_media_return_video():
    assert await return_video(url=URL, mime=None) is not None


async def test_media_return_pdf():
    assert await return_pdf(url=URL, mime=None) is not None


# --- encode path (round_trip_*) ------------------------------------------


async def test_media_round_trip_image():
    img = await return_image(url=URL, mime=None)
    assert await round_trip_image(x=img) is not None


async def test_media_round_trip_audio():
    aud = await return_audio(url=URL, mime=None)
    assert await round_trip_audio(x=aud) is not None


async def test_media_round_trip_video():
    vid = await return_video(url=URL, mime=None)
    assert await round_trip_video(x=vid) is not None


async def test_media_round_trip_pdf():
    pdf = await return_pdf(url=URL, mime=None)
    assert await round_trip_pdf(x=pdf) is not None


async def test_media_round_trip_media():
    m = Media(
        image_field=await return_image(url=URL, mime=None),
        audio_field=await return_audio(url=URL, mime=None),
        video_field=await return_video(url=URL, mime=None),
        pdf_field=await return_pdf(url=URL, mime=None),
    )
    assert await round_trip_media(m=m) is not None


# --- media under a union ---------------------------------------------------
#
# A union member that is media crosses as a media value, not a class or
# scalar: it must come back as its own arm.


async def test_media_round_trip_all_media():
    sent = [
        (Image, await return_image(url=URL, mime=None)),
        (Audio, await return_audio(url=URL, mime=None)),
        (Video, await return_video(url=URL, mime=None)),
        (Pdf, await return_pdf(url=URL, mime=None)),
    ]
    for kind, value in sent:
        returned = await round_trip_all_media(x=value)
        assert type(returned) is kind
        assert returned.url() == URL


async def test_media_round_trip_media_or_image_class():
    # `image | Image`: the media type and the user class whose name collides
    # with it stay distinct arms.
    media = await round_trip_media_or_image_class(x=await return_image(url=URL, mime=None))
    assert type(media) is Image
    assert media.url() == URL

    labelled = LabelledImage(label="cover")
    returned = await round_trip_media_or_image_class(x=labelled)
    assert type(returned) is LabelledImage
    assert returned == labelled


# SDK_PARITY_LINT(skip): validates Python host-created media wrapper encoding
async def test_host_created_media_round_trips_through_optional_list():
    image = Image.from_base64(PNG_B64, "image/png")

    # The engine must build a `baml.media.Image` instance from the host's
    # media value before BAML dispatches this method.
    assert await image_mime_type(x=image) == "image/png"

    nonempty = await round_trip_optional_image_list(x=ListRef[Image]([image]))
    assert nonempty is not None
    assert len(nonempty) == 1
    assert nonempty[0].mime_type() == "image/png"

    empty = await round_trip_optional_image_list(x=ListRef[Image]())
    assert empty is not None
    assert list(empty) == []
    assert await round_trip_optional_image_list(x=None) is None


# SDK_PARITY_LINT(skip): validates the Python media wrapper's from_file, which is BAML's from_file
async def test_host_from_file_reads_now_and_keeps_the_base_name(tmp_path):
    path = tmp_path / "scan.pdf"
    path.write_bytes(b"%PDF-1.7")
    pdf = Pdf.from_file(str(path))
    # The file can go: the value holds its content.
    path.unlink()
    assert pdf.name() == "scan.pdf"
    assert pdf.mime_type() == "application/pdf"
    assert pdf.url() is None

    # The name crosses the call boundary both ways.
    assert (await round_trip_pdf(x=pdf)).name() == "scan.pdf"

    # A file that cannot be read fails when the value is built, with the
    # error BAML code would get.
    with pytest.raises(BamlError) as exc_info:
        Pdf.from_file(str(path))
    assert isinstance(exc_info.value.value, Io)
