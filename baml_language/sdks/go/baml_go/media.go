package baml_go

import (
	"encoding/base64"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

type Image struct{ media mediaValue }
type Audio struct{ media mediaValue }
type Video struct{ media mediaValue }
type Pdf struct{ media mediaValue }

type mediaKind uint8

const (
	mediaKindImage mediaKind = iota + 1
	mediaKindAudio
	mediaKindPDF
	mediaKindVideo
)

type mediaAccessor uint8

const (
	mediaURL mediaAccessor = iota + 1
	mediaBase64
	mediaMIMEType
	mediaName
)

type mediaData struct {
	url      *string
	rawBytes []byte
	base64   *string
	mimeType *string
	name     *string
}

type mediaValue struct {
	data *mediaData
	kind mediaKind
}

func cloneStringPtr(s *string) *string {
	if s == nil {
		return nil
	}
	v := *s
	return &v
}

func mediaDefaultMime(kind mediaKind) string {
	switch kind {
	case mediaKindImage:
		return "image/png"
	case mediaKindAudio:
		return "audio/mpeg"
	case mediaKindVideo:
		return "video/mp4"
	case mediaKindPDF:
		return "application/pdf"
	default:
		return "application/octet-stream"
	}
}

func mediaMimeFor(source string, fallback string) string {
	p := source
	if strings.Contains(source, "://") {
		if q := strings.IndexByte(p, '?'); q >= 0 {
			p = p[:q]
		}
		if f := strings.IndexByte(p, '#'); f >= 0 {
			p = p[:f]
		}
	}
	ext := ""
	if dot := strings.LastIndexByte(p, '.'); dot >= 0 {
		ext = p[dot+1:]
	}
	if strings.ContainsAny(ext, `/\`) {
		return fallback
	}
	audio := strings.HasPrefix(fallback, "audio/")
	switch strings.ToLower(ext) {
	case "jpg", "jpeg":
		return "image/jpeg"
	case "png":
		return "image/png"
	case "webp":
		return "image/webp"
	case "gif":
		return "image/gif"
	case "svg":
		return "image/svg+xml"
	case "wav":
		return "audio/wav"
	case "mp3":
		return "audio/mpeg"
	case "flac":
		return "audio/flac"
	case "ogg":
		return "audio/ogg"
	case "webm":
		if audio {
			return "audio/webm"
		}
		return "video/webm"
	case "mov":
		return "video/quicktime"
	case "mp4":
		if audio {
			return "audio/mp4"
		}
		return "video/mp4"
	case "avi":
		return "video/x-msvideo"
	case "mkv":
		if audio {
			return "audio/x-matroska"
		}
		return "video/x-matroska"
	case "pdf":
		return "application/pdf"
	default:
		return fallback
	}
}

func mediaFileName(filePath string) *string {
	trimmed := filePath
	for len(trimmed) > 1 && (strings.HasSuffix(trimmed, "/") || strings.HasSuffix(trimmed, `\`)) {
		trimmed = trimmed[:len(trimmed)-1]
	}
	base := filepath.Base(trimmed)
	if base == "" || base == "/" || base == ".." || base == "." {
		return nil
	}
	return &base
}

func newNativeMediaFromUrl(kind mediaKind, value string, mimeType *string) (mediaValue, error) {
	if strings.IndexByte(value, 0) >= 0 {
		return mediaValue{}, fmt.Errorf("create media from URL: value contains a NUL byte")
	}
	if mimeType != nil && strings.IndexByte(*mimeType, 0) >= 0 {
		return mediaValue{}, fmt.Errorf("create media from URL: MIME type contains a NUL byte")
	}
	mime := cloneStringPtr(mimeType)
	if mime == nil && kind == mediaKindPDF {
		def := "application/pdf"
		mime = &def
	}
	u := value
	return mediaValue{
		data: &mediaData{url: &u, mimeType: mime},
		kind: kind,
	}, nil
}

func newNativeMediaFromBase64(kind mediaKind, value string, mimeType *string) (mediaValue, error) {
	if strings.IndexByte(value, 0) >= 0 {
		return mediaValue{}, fmt.Errorf("create media from base64: value contains a NUL byte")
	}
	if mimeType != nil && strings.IndexByte(*mimeType, 0) >= 0 {
		return mediaValue{}, fmt.Errorf("create media from base64: MIME type contains a NUL byte")
	}
	b := value
	return mediaValue{
		data: &mediaData{base64: &b, mimeType: cloneStringPtr(mimeType)},
		kind: kind,
	}, nil
}

func newNativeMediaFromFile(kind mediaKind, filePath string, mimeType *string) (mediaValue, error) {
	raw, err := os.ReadFile(filePath)
	if err != nil {
		return mediaValue{}, err
	}
	base := mediaFileName(filePath)
	mime := cloneStringPtr(mimeType)
	if mime == nil {
		src := ""
		if base != nil {
			src = *base
		}
		inferred := mediaMimeFor(src, mediaDefaultMime(kind))
		mime = &inferred
	}
	return mediaValue{
		data: &mediaData{rawBytes: raw, mimeType: mime, name: base},
		kind: kind,
	}, nil
}

func newNativeMediaFromFileContent(kind mediaKind, filePath string, b64 string, mimeType *string) (mediaValue, error) {
	base := mediaFileName(filePath)
	mime := cloneStringPtr(mimeType)
	if mime == nil {
		src := ""
		if base != nil {
			src = *base
		}
		inferred := mediaMimeFor(src, mediaDefaultMime(kind))
		mime = &inferred
	}
	b := b64
	return mediaValue{
		data: &mediaData{base64: &b, mimeType: mime, name: base},
		kind: kind,
	}, nil
}

func (media mediaValue) validate(kind mediaKind) error {
	if media.data == nil {
		return fmt.Errorf("uninitialized BAML media value")
	}
	if media.kind != kind {
		return fmt.Errorf("BAML media kind does not match its Go type")
	}
	return nil
}

func (media mediaValue) nativeFields(kind mediaKind) (url *string, rawBytes []byte, b64 *string, mimeType *string, name *string, err error) {
	if err := media.validate(kind); err != nil {
		return nil, nil, nil, nil, nil, err
	}
	return cloneStringPtr(media.data.url), append([]byte(nil), media.data.rawBytes...), cloneStringPtr(media.data.base64), cloneStringPtr(media.data.mimeType), cloneStringPtr(media.data.name), nil
}

func (media mediaValue) access(kind mediaKind, operation mediaAccessor) (*string, error) {
	if err := media.validate(kind); err != nil {
		return nil, err
	}
	switch operation {
	case mediaURL:
		return cloneStringPtr(media.data.url), nil
	case mediaMIMEType:
		return cloneStringPtr(media.data.mimeType), nil
	case mediaName:
		return cloneStringPtr(media.data.name), nil
	case mediaBase64:
		if media.data.base64 != nil {
			return cloneStringPtr(media.data.base64), nil
		}
		if media.data.rawBytes != nil {
			encoded := base64.StdEncoding.EncodeToString(media.data.rawBytes)
			return &encoded, nil
		}
		return nil, nil
	default:
		return nil, fmt.Errorf("unknown media accessor %d", operation)
	}
}

func NewImageFromUrl(value string, mimeType *string) (Image, error) {
	media, err := newNativeMediaFromUrl(mediaKindImage, value, mimeType)
	return Image{media: media}, err
}

func NewImageFromFile(value string, mimeType *string) (Image, error) {
	media, err := newNativeMediaFromFile(mediaKindImage, value, mimeType)
	return Image{media: media}, err
}

func NewImageFromFileContent(file string, base64 string, mimeType *string) (Image, error) {
	media, err := newNativeMediaFromFileContent(mediaKindImage, file, base64, mimeType)
	return Image{media: media}, err
}

func NewImageFromBase64(value string, mimeType *string) (Image, error) {
	media, err := newNativeMediaFromBase64(mediaKindImage, value, mimeType)
	return Image{media: media}, err
}

func NewAudioFromUrl(value string, mimeType *string) (Audio, error) {
	media, err := newNativeMediaFromUrl(mediaKindAudio, value, mimeType)
	return Audio{media: media}, err
}

func NewAudioFromFile(value string, mimeType *string) (Audio, error) {
	media, err := newNativeMediaFromFile(mediaKindAudio, value, mimeType)
	return Audio{media: media}, err
}

func NewAudioFromFileContent(file string, base64 string, mimeType *string) (Audio, error) {
	media, err := newNativeMediaFromFileContent(mediaKindAudio, file, base64, mimeType)
	return Audio{media: media}, err
}

func NewAudioFromBase64(value string, mimeType *string) (Audio, error) {
	media, err := newNativeMediaFromBase64(mediaKindAudio, value, mimeType)
	return Audio{media: media}, err
}

func NewVideoFromUrl(value string, mimeType *string) (Video, error) {
	media, err := newNativeMediaFromUrl(mediaKindVideo, value, mimeType)
	return Video{media: media}, err
}

func NewVideoFromFile(value string, mimeType *string) (Video, error) {
	media, err := newNativeMediaFromFile(mediaKindVideo, value, mimeType)
	return Video{media: media}, err
}

func NewVideoFromFileContent(file string, base64 string, mimeType *string) (Video, error) {
	media, err := newNativeMediaFromFileContent(mediaKindVideo, file, base64, mimeType)
	return Video{media: media}, err
}

func NewVideoFromBase64(value string, mimeType *string) (Video, error) {
	media, err := newNativeMediaFromBase64(mediaKindVideo, value, mimeType)
	return Video{media: media}, err
}

func NewPdfFromUrl(value string, mimeType *string) (Pdf, error) {
	media, err := newNativeMediaFromUrl(mediaKindPDF, value, mimeType)
	return Pdf{media: media}, err
}

func NewPdfFromFile(value string, mimeType *string) (Pdf, error) {
	media, err := newNativeMediaFromFile(mediaKindPDF, value, mimeType)
	return Pdf{media: media}, err
}

func NewPdfFromFileContent(file string, base64 string, mimeType *string) (Pdf, error) {
	media, err := newNativeMediaFromFileContent(mediaKindPDF, file, base64, mimeType)
	return Pdf{media: media}, err
}

func NewPdfFromBase64(value string, mimeType *string) (Pdf, error) {
	media, err := newNativeMediaFromBase64(mediaKindPDF, value, mimeType)
	return Pdf{media: media}, err
}

// NativeFields returns the five wire fields of a media value for generated
// native codecs.
func (value Image) NativeFields() (*string, []byte, *string, *string, *string, error) {
	return value.media.nativeFields(mediaKindImage)
}
func (value Audio) NativeFields() (*string, []byte, *string, *string, *string, error) {
	return value.media.nativeFields(mediaKindAudio)
}
func (value Video) NativeFields() (*string, []byte, *string, *string, *string, error) {
	return value.media.nativeFields(mediaKindVideo)
}
func (value Pdf) NativeFields() (*string, []byte, *string, *string, *string, error) {
	return value.media.nativeFields(mediaKindPDF)
}

func NewImageFromNativeFields(url *string, rawBytes []byte, b64 *string, mimeType *string, name *string) Image {
	return Image{media: mediaValue{data: &mediaData{url: url, rawBytes: rawBytes, base64: b64, mimeType: mimeType, name: name}, kind: mediaKindImage}}
}
func NewAudioFromNativeFields(url *string, rawBytes []byte, b64 *string, mimeType *string, name *string) Audio {
	return Audio{media: mediaValue{data: &mediaData{url: url, rawBytes: rawBytes, base64: b64, mimeType: mimeType, name: name}, kind: mediaKindAudio}}
}
func NewVideoFromNativeFields(url *string, rawBytes []byte, b64 *string, mimeType *string, name *string) Video {
	return Video{media: mediaValue{data: &mediaData{url: url, rawBytes: rawBytes, base64: b64, mimeType: mimeType, name: name}, kind: mediaKindVideo}}
}
func NewPdfFromNativeFields(url *string, rawBytes []byte, b64 *string, mimeType *string, name *string) Pdf {
	return Pdf{media: mediaValue{data: &mediaData{url: url, rawBytes: rawBytes, base64: b64, mimeType: mimeType, name: name}, kind: mediaKindPDF}}
}

func (Image) BAMLType() BAMLType { return ImageBAMLType() }
func (Audio) BAMLType() BAMLType { return AudioBAMLType() }
func (Video) BAMLType() BAMLType { return VideoBAMLType() }
func (Pdf) BAMLType() BAMLType   { return PdfBAMLType() }

func (value Image) Url() (*string, error)  { return value.media.access(mediaKindImage, mediaURL) }
func (value Image) Name() (*string, error) { return value.media.access(mediaKindImage, mediaName) }
func (value Image) MimeType() (*string, error) {
	return value.media.access(mediaKindImage, mediaMIMEType)
}
func (value Audio) Url() (*string, error)  { return value.media.access(mediaKindAudio, mediaURL) }
func (value Audio) Name() (*string, error) { return value.media.access(mediaKindAudio, mediaName) }
func (value Audio) MimeType() (*string, error) {
	return value.media.access(mediaKindAudio, mediaMIMEType)
}
func (value Video) Url() (*string, error)  { return value.media.access(mediaKindVideo, mediaURL) }
func (value Video) Name() (*string, error) { return value.media.access(mediaKindVideo, mediaName) }
func (value Video) MimeType() (*string, error) {
	return value.media.access(mediaKindVideo, mediaMIMEType)
}
func (value Pdf) Url() (*string, error)      { return value.media.access(mediaKindPDF, mediaURL) }
func (value Pdf) Name() (*string, error)     { return value.media.access(mediaKindPDF, mediaName) }
func (value Pdf) MimeType() (*string, error) { return value.media.access(mediaKindPDF, mediaMIMEType) }
