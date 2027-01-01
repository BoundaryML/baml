package sdk_test

import (
	"context"
	"os"
	"path/filepath"
	"testing"

	"baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml_go"
)

const mediaURL = "https://example.com/asset"
const mediaBase64 = "aGVsbG8="

var (
	_ func(context.Context, string, *string, ...baml_go.CallOption) (baml_go.Image, error)                                                   = baml_sdk.MediaReturnImage
	_ func(context.Context, string, *string, ...baml_go.CallOption) (baml_go.Audio, error)                                                   = baml_sdk.MediaReturnAudio
	_ func(context.Context, string, *string, ...baml_go.CallOption) (baml_go.Video, error)                                                   = baml_sdk.MediaReturnVideo
	_ func(context.Context, string, *string, ...baml_go.CallOption) (baml_go.Pdf, error)                                                     = baml_sdk.MediaReturnPdf
	_ func(context.Context, baml_go.Image, ...baml_go.CallOption) (baml_go.Image, error)                                                     = baml_sdk.MediaRoundTripImage
	_ func(context.Context, baml_go.Audio, ...baml_go.CallOption) (baml_go.Audio, error)                                                     = baml_sdk.MediaRoundTripAudio
	_ func(context.Context, baml_go.Video, ...baml_go.CallOption) (baml_go.Video, error)                                                     = baml_sdk.MediaRoundTripVideo
	_ func(context.Context, baml_go.Pdf, ...baml_go.CallOption) (baml_go.Pdf, error)                                                         = baml_sdk.MediaRoundTripPdf
	_ func(context.Context, *baml_go.Image, ...baml_go.CallOption) (*baml_go.Image, error)                                                   = baml_sdk.MediaRoundTripOptionalImage
	_ func(context.Context, *baml_sdk.ListRef[baml_go.Image], ...baml_go.CallOption) (*baml_sdk.ListRef[baml_go.Image], error)               = baml_sdk.MediaRoundTripImageList
	_ func(context.Context, *baml_sdk.MapRef[string, baml_go.Image], ...baml_go.CallOption) (*baml_sdk.MapRef[string, baml_go.Image], error) = baml_sdk.MediaRoundTripImageMap
	_ func(context.Context, baml_sdk.AudioOrImage, ...baml_go.CallOption) (baml_sdk.AudioOrImage, error)                                     = baml_sdk.MediaRoundTripImageOrAudio
	_ func(context.Context, baml_sdk.ImageOrMediaImage, ...baml_go.CallOption) (baml_sdk.ImageOrMediaImage, error)                           = baml_sdk.MediaRoundTripMediaOrImageClass
	_ func(context.Context, baml_sdk.AudioOrImageOrPdfOrVideo, ...baml_go.CallOption) (baml_sdk.AudioOrImageOrPdfOrVideo, error)             = baml_sdk.MediaRoundTripAllMedia
)

func assertOptionalString(t *testing.T, got *string, want string) {
	t.Helper()
	if got == nil || *got != want {
		t.Fatalf("got %#v, want %q", got, want)
	}
}

func Test_media_return_and_round_trip_all_kinds(t *testing.T) {
	ctx := context.Background()
	mime := "application/octet-stream"

	image, err := baml_sdk.MediaReturnImage(ctx, mediaURL, &mime)
	if err != nil {
		t.Fatal(err)
	}
	audio, err := baml_sdk.MediaReturnAudio(ctx, mediaURL, &mime)
	if err != nil {
		t.Fatal(err)
	}
	video, err := baml_sdk.MediaReturnVideo(ctx, mediaURL, &mime)
	if err != nil {
		t.Fatal(err)
	}
	pdf, err := baml_sdk.MediaReturnPdf(ctx, mediaURL, &mime)
	if err != nil {
		t.Fatal(err)
	}

	for name, check := range map[string]func() error{
		"image": func() error { _, err := baml_sdk.MediaRoundTripImage(ctx, image); return err },
		"audio": func() error { _, err := baml_sdk.MediaRoundTripAudio(ctx, audio); return err },
		"video": func() error { _, err := baml_sdk.MediaRoundTripVideo(ctx, video); return err },
		"pdf":   func() error { _, err := baml_sdk.MediaRoundTripPdf(ctx, pdf); return err },
	} {
		if err := check(); err != nil {
			t.Fatalf("%s round trip: %v", name, err)
		}
	}
	assertOptionalString(t, mustImageUrl(t, image), mediaURL)
	assertOptionalString(t, mustImageMime(t, image), mime)

	got, err := baml_sdk.MediaReservedMediaNames(ctx, image, audio, video, pdf)
	if err != nil {
		t.Fatal(err)
	}
	assertOptionalString(t, mustImageUrl(t, got), mediaURL)

	mediaClass, err := baml_sdk.NewMediaMedia(ctx, image, audio, video, pdf)
	if err != nil {
		t.Fatal(err)
	}
	defer mediaClass.Close()
	gotClass, err := baml_sdk.MediaRoundTripMedia(ctx, mediaClass)
	if err != nil || gotClass != mediaClass {
		t.Fatalf("MediaRoundTripMedia = %#v, %v", gotClass, err)
	}
	gotImgField, err := gotClass.ImageField(ctx)
	if err != nil {
		t.Fatal(err)
	}
	assertOptionalString(t, mustImageUrl(t, gotImgField), mediaURL)

	imageUnion, err := baml_sdk.MediaRoundTripImageOrAudio(ctx, baml_sdk.NewAudioOrImageFromImage(image))
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := imageUnion.(baml_sdk.AudioOrImageImage); !ok {
		t.Fatalf("image union returned %T", imageUnion)
	}
	audioUnion, err := baml_sdk.MediaRoundTripImageOrAudio(ctx, baml_sdk.NewAudioOrImageFromAudio(audio))
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := audioUnion.(baml_sdk.AudioOrImageAudio); !ok {
		t.Fatalf("audio union returned %T", audioUnion)
	}
}

func Test_media_round_trip_all_media(t *testing.T) {
	ctx := context.Background()
	image, err := baml_go.NewImageFromUrl(mediaURL, nil)
	if err != nil {
		t.Fatal(err)
	}
	audio, err := baml_go.NewAudioFromUrl(mediaURL, nil)
	if err != nil {
		t.Fatal(err)
	}
	video, err := baml_go.NewVideoFromUrl(mediaURL, nil)
	if err != nil {
		t.Fatal(err)
	}
	pdf, err := baml_go.NewPdfFromUrl(mediaURL, nil)
	if err != nil {
		t.Fatal(err)
	}
	for _, input := range []baml_sdk.AudioOrImageOrPdfOrVideo{
		baml_sdk.NewAudioOrImageOrPdfOrVideoFromImage(image),
		baml_sdk.NewAudioOrImageOrPdfOrVideoFromAudio(audio),
		baml_sdk.NewAudioOrImageOrPdfOrVideoFromVideo(video),
		baml_sdk.NewAudioOrImageOrPdfOrVideoFromPdf(pdf),
	} {
		got, err := baml_sdk.MediaRoundTripAllMedia(ctx, input)
		if err != nil {
			t.Fatalf("%T input: %v", input, err)
		}
		var url *string
		switch v := got.(type) {
		case baml_sdk.AudioOrImageOrPdfOrVideoImage:
			url, err = v.Value.Url()
		case baml_sdk.AudioOrImageOrPdfOrVideoAudio:
			url, err = v.Value.Url()
		case baml_sdk.AudioOrImageOrPdfOrVideoVideo:
			url, err = v.Value.Url()
		case baml_sdk.AudioOrImageOrPdfOrVideoPdf:
			url, err = v.Value.Url()
		default:
			t.Fatalf("unexpected arm %T", got)
		}
		if err != nil {
			t.Fatal(err)
		}
		assertOptionalString(t, url, mediaURL)
	}
}

func Test_media_round_trip_media_or_image_class(t *testing.T) {
	ctx := context.Background()
	image, err := baml_go.NewImageFromUrl(mediaURL, nil)
	if err != nil {
		t.Fatal(err)
	}
	media, err := baml_sdk.MediaRoundTripMediaOrImageClass(ctx, baml_sdk.NewImageOrMediaImageFromImage(image))
	if err != nil {
		t.Fatal(err)
	}
	gotImage, ok := media.(baml_sdk.ImageOrMediaImageImage)
	if !ok {
		t.Fatalf("media arm came back as %T", media)
	}
	assertOptionalString(t, mustImageUrl(t, gotImage.Value), mediaURL)

	labelled, err := baml_sdk.NewMediaImage(ctx, "cover")
	if err != nil {
		t.Fatal(err)
	}
	defer labelled.Close()
	class, err := baml_sdk.MediaRoundTripMediaOrImageClass(ctx, baml_sdk.NewImageOrMediaImageFromMediaImage(labelled))
	if err != nil {
		t.Fatal(err)
	}
	if got, ok := class.(*baml_sdk.MediaImage); !ok || got != labelled {
		t.Fatalf("class arm = %#v (%T); want %#v", got, class, labelled)
	}
}

func Test_media_constructors_and_accessors(t *testing.T) {
	mime := "text/plain"
	image, err := baml_go.NewImageFromBase64(mediaBase64, &mime)
	if err != nil {
		t.Fatal(err)
	}
	assertOptionalString(t, mustImageMime(t, image), mime)
	if url, err := image.Url(); err != nil || url != nil {
		t.Fatalf("base64 image URL = %#v, %v; want nil", url, err)
	}
	if name, err := image.Name(); err != nil || name != nil {
		t.Fatalf("base64 image name = %#v, %v; want nil", name, err)
	}

	audio, err := baml_go.NewAudioFromUrl(mediaURL, nil)
	if err != nil {
		t.Fatal(err)
	}
	url, err := audio.Url()
	if err != nil {
		t.Fatal(err)
	}
	assertOptionalString(t, url, mediaURL)
	if got, err := audio.MimeType(); err != nil || got != nil {
		t.Fatalf("URL audio MIME type = %#v, %v; want nil", got, err)
	}
	if got, err := audio.Name(); err != nil || got != nil {
		t.Fatalf("URL audio name = %#v, %v; want nil", got, err)
	}

	file, err := os.CreateTemp(t.TempDir(), "media-*")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := file.WriteString("payload"); err != nil {
		t.Fatal(err)
	}
	if err := file.Close(); err != nil {
		t.Fatal(err)
	}
	video, err := baml_go.NewVideoFromFile(file.Name(), &mime)
	if err != nil {
		t.Fatal(err)
	}
	// The value holds the file's content and base name, read now.
	if err := os.Remove(file.Name()); err != nil {
		t.Fatal(err)
	}
	name, err := video.Name()
	if err != nil {
		t.Fatal(err)
	}
	assertOptionalString(t, name, filepath.Base(file.Name()))
	if _, err := baml_go.NewVideoFromFile(file.Name(), &mime); err == nil {
		t.Fatal("a missing file was accepted")
	}
	if got, err := video.Url(); err != nil || got != nil {
		t.Fatalf("file video URL = %#v, %v; want nil", got, err)
	}

	pdf, err := baml_go.NewPdfFromBase64(mediaBase64, nil)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := pdf.MimeType(); err != nil || got != nil {
		t.Fatalf("base64 PDF MIME type = %#v, %v; want nil", got, err)
	}
	if got, err := pdf.Url(); err != nil || got != nil {
		t.Fatalf("base64 PDF URL = %#v, %v; want nil", got, err)
	}
	if got, err := pdf.Name(); err != nil || got != nil {
		t.Fatalf("base64 PDF name = %#v, %v; want nil", got, err)
	}
	if _, err := baml_sdk.MediaRoundTripPdf(context.Background(), pdf); err != nil {
		t.Fatal(err)
	}
}

func Test_media_nested_optional_and_containers(t *testing.T) {
	ctx := context.Background()
	image, err := baml_go.NewImageFromUrl(mediaURL, nil)
	if err != nil {
		t.Fatal(err)
	}

	if got, err := baml_sdk.MediaRoundTripOptionalImage(ctx, nil); err != nil || got != nil {
		t.Fatalf("null optional = %#v, %v", got, err)
	}
	gotOptional, err := baml_sdk.MediaRoundTripOptionalImage(ctx, &image)
	if err != nil || gotOptional == nil {
		t.Fatalf("present optional = %#v, %v", gotOptional, err)
	}

	imageList, err := baml_sdk.NewListRef[baml_go.Image](ctx, image, image)
	if err != nil {
		t.Fatal(err)
	}
	defer imageList.Close()
	images, err := baml_sdk.MediaRoundTripImageList(ctx, imageList)
	if err != nil || images != imageList {
		t.Fatalf("list = %#v, %v", images, err)
	}
	if n, err := images.Len(ctx); err != nil || n != 2 {
		t.Fatalf("list len = %d, %v", n, err)
	}

	imageMapIn, err := baml_sdk.NewMapRefFrom[string, baml_go.Image](ctx, map[string]baml_go.Image{"a": image})
	if err != nil {
		t.Fatal(err)
	}
	defer imageMapIn.Close()
	imageMap, err := baml_sdk.MediaRoundTripImageMap(ctx, imageMapIn)
	if err != nil || imageMap != imageMapIn {
		t.Fatalf("map = %#v, %v", imageMap, err)
	}
	if n, err := imageMap.Len(ctx); err != nil || n != 1 {
		t.Fatalf("map len = %d, %v", n, err)
	}

	imgs, err := baml_sdk.NewListRef[baml_go.Image](ctx, image)
	if err != nil {
		t.Fatal(err)
	}
	defer imgs.Close()
	optImgs, err := baml_sdk.NewListRef[*baml_go.Image](ctx, nil, &image)
	if err != nil {
		t.Fatal(err)
	}
	defer optImgs.Close()
	imgsByName, err := baml_sdk.NewMapRefFrom[string, baml_go.Image](ctx, map[string]baml_go.Image{"image": image})
	if err != nil {
		t.Fatal(err)
	}
	defer imgsByName.Close()
	emptyImgs, err := baml_sdk.NewListRef[baml_go.Image](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyImgs.Close()
	shapes, err := baml_sdk.NewMediaMediaShapes(ctx, &image, imgs, optImgs, imgsByName, emptyImgs)
	if err != nil {
		t.Fatal(err)
	}
	defer shapes.Close()
	gotShapes, err := baml_sdk.MediaRoundTripMediaShapes(ctx, shapes)
	if err != nil || gotShapes != shapes {
		t.Fatalf("shapes = %#v, %v", gotShapes, err)
	}
	if gotImgs, err := gotShapes.Images(ctx); err != nil || gotImgs != imgs {
		t.Fatalf("shapes.Images = %#v, %v", gotImgs, err)
	}
	if gotOptImgs, err := gotShapes.OptionalImages(ctx); err != nil || gotOptImgs != optImgs {
		t.Fatalf("shapes.OptionalImages = %#v, %v", gotOptImgs, err)
	}
	if gotOptList, err := gotShapes.OptionalList(ctx); err != nil || gotOptList != emptyImgs {
		t.Fatalf("shapes.OptionalList = %#v, %v", gotOptList, err)
	}
}

func mustImageUrl(t *testing.T, value baml_go.Image) *string {
	t.Helper()
	got, err := value.Url()
	if err != nil {
		t.Fatal(err)
	}
	return got
}

func mustImageMime(t *testing.T, value baml_go.Image) *string {
	t.Helper()
	got, err := value.MimeType()
	if err != nil {
		t.Fatal(err)
	}
	return got
}
