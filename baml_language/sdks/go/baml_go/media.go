package baml_go

import (
	"context"
	"encoding/base64"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"

	"github.com/boundaryml/baml-go/internal/cffi"
)

// Image, Audio, Video, and Pdf are owned BAML media values. Copies of one Go
// value share the same underlying handle safely. The handle remains live until
// the last copy becomes unreachable; values may be passed back into BAML any
// number of times because each call serializes the canonical media payload.
type Image struct{ media mediaValue }
type Audio struct{ media mediaValue }
type Video struct{ media mediaValue }
type Pdf struct{ media mediaValue }

type mediaKind uint8

const (
	mediaKindImage mediaKind = iota + 1
	mediaKindAudio
	mediaKindVideo
	mediaKindPDF
)

type mediaHandle struct {
	key        uint64
	handleType cffi.BamlHandleType
}

type mediaData struct {
	url      *string
	rawBytes []byte
	base64   *string
	mimeType *string
	name     *string
}

type mediaValue struct {
	handle *mediaHandle
	data   *mediaData
	kind   mediaKind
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
		return mediaValue{}, fmt.Errorf("%s: value contains a NUL byte", mediaFromURL)
	}
	if mimeType != nil && strings.IndexByte(*mimeType, 0) >= 0 {
		return mediaValue{}, fmt.Errorf("%s: MIME type contains a NUL byte", mediaFromURL)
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
		return mediaValue{}, fmt.Errorf("%s: value contains a NUL byte", mediaFromBase64)
	}
	if mimeType != nil && strings.IndexByte(*mimeType, 0) >= 0 {
		return mediaValue{}, fmt.Errorf("%s: MIME type contains a NUL byte", mediaFromBase64)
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

var (
	cloneInboundHandle          = nativeHandleClone
	accessInboundMedia          = nativeMediaAccess
	releaseInboundHandle        = nativeHandleRelease
	cloneOutboundMediaHandle    = nativeHandleClone
	constructPortableMedia      = constructMedia
	constructPortableNamedMedia = constructFileContentMedia
	releaseMediaHandle          = nativeHandleRelease
	releaseOutboundHandle       = nativeHandleRelease
	validateOutboundMediaHandle = func(key uint64, handleType cffi.BamlHandleType) error {
		_, err := nativeMediaAccess(mediaMIMEType, key, handleType)
		return err
	}
)

func ownOutboundHandles(value *cffi.BamlOutboundValue) *resultOwner {
	return ownOutboundHandleKeys(appendOutboundHandles(nil, value))
}

// ownOutboundHandleKeys owns one engine reference per entry of keys: a key
// that occurs twice was transferred twice.
func ownOutboundHandleKeys(keys []uint64) *resultOwner {
	if len(keys) == 0 {
		return nil
	}
	owner := &resultOwner{keys: keys}
	runtime.SetFinalizer(owner, finalizeResultOwner)
	return owner
}

func releaseResultOwner(owner *resultOwner) {
	if owner == nil {
		return
	}
	runtime.SetFinalizer(owner, nil)
	finalizeResultOwner(owner)
}

func finalizeResultOwner(owner *resultOwner) {
	if owner == nil {
		return
	}
	for _, key := range owner.keys {
		if key != 0 {
			releaseOutboundHandle(key)
		}
	}
	owner.keys = nil
}

// appendOutboundHandles appends the engine references value transfers to
// Go, once per occurrence: every engine handle, every live head of a returned
// `type` value, and the pin of every host-value handle. A host key is Go's
// own registration; its pin is the engine's hold on it, which keeps the key
// registered until the owner releases the pin.
func appendOutboundHandles(keys []uint64, value *cffi.BamlOutboundValue) []uint64 {
	stack := []*cffi.BamlOutboundValue{value}
	for len(stack) > 0 {
		last := len(stack) - 1
		value = stack[last]
		stack = stack[:last]
		if value == nil {
			continue
		}
		switch item := value.Value.(type) {
		case *cffi.BamlOutboundValue_HandleValue:
			if item.HandleValue == nil || item.HandleValue.Key == 0 {
				continue
			}
			switch item.HandleValue.HandleType {
			case cffi.BamlHandleType_HOST_VALUE_CALLABLE, cffi.BamlHandleType_HOST_VALUE_OPAQUE:
				if pin := item.HandleValue.Pin; pin != 0 {
					keys = append(keys, pin)
				}
			default:
				keys = append(keys, item.HandleValue.Key)
			}
		case *cffi.BamlOutboundValue_TyValue:
			keys = append(keys, liveHeadKeys(item.TyValue)...)
		case *cffi.BamlOutboundValue_ClassValue:
			if item.ClassValue != nil {
				for _, field := range item.ClassValue.Fields {
					if field != nil {
						stack = append(stack, field.Value)
					}
				}
			}
		case *cffi.BamlOutboundValue_ListValue:
			if item.ListValue != nil {
				stack = append(stack, item.ListValue.Items...)
			}
		case *cffi.BamlOutboundValue_TupleValue:
			if item.TupleValue != nil {
				stack = append(stack, item.TupleValue.Items...)
			}
		case *cffi.BamlOutboundValue_MapValue:
			if item.MapValue != nil {
				for _, entry := range item.MapValue.Entries {
					if entry != nil {
						stack = append(stack, entry.Value)
					}
				}
			}
		case *cffi.BamlOutboundValue_UnionVariantValue:
			if item.UnionVariantValue != nil {
				stack = append(stack, item.UnionVariantValue.Value)
			}
		}
	}
	return keys
}

type mediaConstructor uint8

const (
	mediaFromURL mediaConstructor = iota + 1
	mediaFromBase64
	mediaFromFileContent
)

func (operation mediaConstructor) String() string {
	switch operation {
	case mediaFromURL:
		return "create BAML media from URL"
	case mediaFromBase64:
		return "create BAML media from base64"
	case mediaFromFileContent:
		return "create BAML media from file content"
	default:
		return fmt.Sprintf("create BAML media (operation %d)", operation)
	}
}

type mediaAccessor uint8

const (
	mediaURL mediaAccessor = iota + 1
	mediaName
	mediaBase64
	mediaMIMEType
)

func (operation mediaAccessor) String() string {
	switch operation {
	case mediaURL:
		return "read BAML media URL"
	case mediaName:
		return "read BAML media name"
	case mediaBase64:
		return "read BAML media base64"
	case mediaMIMEType:
		return "read BAML media MIME type"
	default:
		return fmt.Sprintf("read BAML media (operation %d)", operation)
	}
}

func mediaConstructorKind(kind mediaKind) cffi.MediaTypeEnum {
	// The constructor ABI shares MediaTypeEnum's historical order, in which
	// PDF precedes Video. BamlTyMediaKind uses the semantic order below.
	switch kind {
	case mediaKindImage:
		return cffi.MediaTypeEnum_IMAGE
	case mediaKindAudio:
		return cffi.MediaTypeEnum_AUDIO
	case mediaKindPDF:
		return cffi.MediaTypeEnum_PDF
	case mediaKindVideo:
		return cffi.MediaTypeEnum_VIDEO
	default:
		return cffi.MediaTypeEnum_MEDIA_TYPE_UNSPECIFIED
	}
}

func mediaDescriptorKind(kind mediaKind) cffi.BamlTyMediaKind {
	switch kind {
	case mediaKindImage:
		return cffi.BamlTyMediaKind_BAML_TY_MEDIA_KIND_IMAGE
	case mediaKindAudio:
		return cffi.BamlTyMediaKind_BAML_TY_MEDIA_KIND_AUDIO
	case mediaKindVideo:
		return cffi.BamlTyMediaKind_BAML_TY_MEDIA_KIND_VIDEO
	case mediaKindPDF:
		return cffi.BamlTyMediaKind_BAML_TY_MEDIA_KIND_PDF
	default:
		return cffi.BamlTyMediaKind_BAML_TY_MEDIA_KIND_UNSPECIFIED
	}
}

func expectedMediaHandle(kind mediaKind) cffi.BamlHandleType {
	switch kind {
	case mediaKindImage:
		return cffi.BamlHandleType_ADT_MEDIA_IMAGE
	case mediaKindAudio:
		return cffi.BamlHandleType_ADT_MEDIA_AUDIO
	case mediaKindVideo:
		return cffi.BamlHandleType_ADT_MEDIA_VIDEO
	case mediaKindPDF:
		return cffi.BamlHandleType_ADT_MEDIA_PDF
	default:
		return cffi.BamlHandleType_HANDLE_UNSPECIFIED
	}
}

func mediaClassName(kind mediaKind) string {
	switch kind {
	case mediaKindImage:
		return "baml.media.Image"
	case mediaKindAudio:
		return "baml.media.Audio"
	case mediaKindVideo:
		return "baml.media.Video"
	case mediaKindPDF:
		return "baml.media.Pdf"
	default:
		return ""
	}
}

func constructMedia(operation mediaConstructor, kind mediaKind, value string, mimeType *string) (mediaValue, error) {
	if strings.IndexByte(value, 0) >= 0 {
		return mediaValue{}, fmt.Errorf("%s: value contains a NUL byte", operation)
	}
	if mimeType != nil && strings.IndexByte(*mimeType, 0) >= 0 {
		return mediaValue{}, fmt.Errorf("%s: MIME type contains a NUL byte", operation)
	}
	if err := ensureNativeRuntime(context.Background()); err != nil {
		return mediaValue{}, err
	}
	key, handleType, err := nativeMediaConstruct(operation, mediaConstructorKind(kind), value, mimeType)
	return adoptMedia(operation, kind, key, handleType, err)
}

// constructFileContentMedia builds media from base64 content that was read
// from file: named by its base name, with the MIME type it implies unless
// one is given. Reads nothing.
func constructFileContentMedia(kind mediaKind, file string, base64 string, mimeType *string) (mediaValue, error) {
	operation := mediaFromFileContent
	for _, input := range []string{file, base64} {
		if strings.IndexByte(input, 0) >= 0 {
			return mediaValue{}, fmt.Errorf("%s: value contains a NUL byte", operation)
		}
	}
	if mimeType != nil && strings.IndexByte(*mimeType, 0) >= 0 {
		return mediaValue{}, fmt.Errorf("%s: MIME type contains a NUL byte", operation)
	}
	if err := ensureNativeRuntime(context.Background()); err != nil {
		return mediaValue{}, err
	}
	key, handleType, err := nativeMediaFromFileContent(mediaConstructorKind(kind), file, base64, mimeType)
	return adoptMedia(operation, kind, key, handleType, err)
}

// adoptMedia takes ownership of a handle a native constructor returned.
func adoptMedia(operation mediaConstructor, kind mediaKind, key uint64, handleType cffi.BamlHandleType, err error) (mediaValue, error) {
	if err != nil {
		return mediaValue{}, err
	}
	if key == 0 {
		return mediaValue{}, fmt.Errorf("%s: runtime returned a zero handle", operation)
	}
	if expected := expectedMediaHandle(kind); handleType != expected {
		nativeHandleRelease(key)
		return mediaValue{}, fmt.Errorf("%s: runtime returned handle type %d, expected %d", operation, handleType, expected)
	}
	handle := &mediaHandle{key: key, handleType: handleType}
	runtime.SetFinalizer(handle, finalizeMediaHandle)
	return mediaValue{handle: handle, kind: kind}, nil
}

func mediaFromOwnedHandle(key uint64, handleType cffi.BamlHandleType, kind mediaKind) (mediaValue, error) {
	if key == 0 {
		return mediaValue{}, fmt.Errorf("BAML returned a zero media handle")
	}
	if expected := expectedMediaHandle(kind); handleType != expected {
		return mediaValue{}, fmt.Errorf("BAML returned media handle type %d, expected %d", handleType, expected)
	}
	if err := validateOutboundMediaHandle(key, handleType); err != nil {
		return mediaValue{}, fmt.Errorf("validate BAML media handle: %w", err)
	}
	cloned, err := cloneOutboundMediaHandle(key)
	if err != nil {
		return mediaValue{}, err
	}
	handle := &mediaHandle{key: cloned, handleType: handleType}
	runtime.SetFinalizer(handle, finalizeMediaHandle)
	return mediaValue{handle: handle, kind: kind}, nil
}

func finalizeMediaHandle(handle *mediaHandle) {
	if handle != nil && handle.key != 0 {
		releaseMediaHandle(handle.key)
		handle.key = 0
	}
}

func (media mediaValue) validate(kind mediaKind) error {
	if media.data != nil {
		if media.kind != kind {
			return fmt.Errorf("BAML media kind does not match its Go type")
		}
		return nil
	}
	if media.handle == nil || media.handle.key == 0 {
		return fmt.Errorf("uninitialized BAML media value")
	}
	if media.kind != kind || media.handle.handleType != expectedMediaHandle(kind) {
		return fmt.Errorf("BAML media kind does not match its Go type")
	}
	return nil
}

func (media mediaValue) nativeFields(kind mediaKind) (url *string, rawBytes []byte, b64 *string, mimeType *string, name *string, err error) {
	if err := media.validate(kind); err != nil {
		return nil, nil, nil, nil, nil, err
	}
	if media.data != nil {
		return cloneStringPtr(media.data.url), append([]byte(nil), media.data.rawBytes...), cloneStringPtr(media.data.base64), cloneStringPtr(media.data.mimeType), cloneStringPtr(media.data.name), nil
	}
	url, err = media.access(kind, mediaURL)
	if err != nil {
		return nil, nil, nil, nil, nil, err
	}
	mimeType, err = media.access(kind, mediaMIMEType)
	if err != nil {
		return nil, nil, nil, nil, nil, err
	}
	name, err = media.access(kind, mediaName)
	if err != nil {
		return nil, nil, nil, nil, nil, err
	}
	if url == nil {
		b64, err = media.access(kind, mediaBase64)
		if err != nil {
			return nil, nil, nil, nil, nil, err
		}
	}
	return url, nil, b64, mimeType, name, nil
}

func (media mediaValue) input(kind mediaKind) Input {
	if err := media.validate(kind); err != nil {
		return InvalidInput(err.Error())
	}
	handle := media.handle
	return Input{deferred: &inputEncoder{encode: func(transaction *inputTransaction) (*cffi.InboundValue, error) {
		_ = transaction // media is serialized data; no handle lifetime transfers.
		payload := &cffi.BamlValueMedia{Media: mediaConstructorKind(kind)}
		mimeType, err := accessInboundMedia(mediaMIMEType, handle.key, handle.handleType)
		if err != nil {
			return nil, err
		}
		payload.MimeType = mimeType

		url, err := accessInboundMedia(mediaURL, handle.key, handle.handleType)
		if err != nil {
			return nil, err
		}
		if url != nil {
			payload.Value = &cffi.BamlValueMedia_Url{Url: *url}
		} else {
			base64, err := accessInboundMedia(mediaBase64, handle.key, handle.handleType)
			if err != nil {
				return nil, err
			}
			if base64 == nil {
				return nil, fmt.Errorf("BAML media value has no portable payload")
			}
			// Content read from a file keeps the file's name.
			name, err := accessInboundMedia(mediaName, handle.key, handle.handleType)
			if err != nil {
				return nil, err
			}
			if name != nil {
				payload.Value = &cffi.BamlValueMedia_FileContent{
					FileContent: &cffi.BamlValueMediaFileContent{Name: *name, Base64: *base64},
				}
			} else {
				payload.Value = &cffi.BamlValueMedia_Base64{Base64: *base64}
			}
		}
		runtime.KeepAlive(handle)
		return &cffi.InboundValue{Value: &cffi.InboundValue_MediaValue{MediaValue: payload}}, nil
	}}}
}

func (media mediaValue) access(kind mediaKind, operation mediaAccessor) (*string, error) {
	if err := media.validate(kind); err != nil {
		return nil, err
	}
	if media.data != nil {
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
			return nil, fmt.Errorf("unknown media accessor %s", operation)
		}
	}
	value, err := nativeMediaAccess(operation, media.handle.key, media.handle.handleType)
	runtime.KeepAlive(media.handle)
	return value, err
}

// mediaFromFile always fails: reading a file was the embedded engine's work.
func mediaFromFile(mediaKind, string, *string) (Value, error) {
	return Value{}, errNoEngine
}

func newImage(operation mediaConstructor, value string, mimeType *string) (Image, error) {
	media, err := constructMedia(operation, mediaKindImage, value, mimeType)
	return Image{media: media}, err
}
func newAudio(operation mediaConstructor, value string, mimeType *string) (Audio, error) {
	media, err := constructMedia(operation, mediaKindAudio, value, mimeType)
	return Audio{media: media}, err
}
func newVideo(operation mediaConstructor, value string, mimeType *string) (Video, error) {
	media, err := constructMedia(operation, mediaKindVideo, value, mimeType)
	return Video{media: media}, err
}
func newPdf(operation mediaConstructor, value string, mimeType *string) (Pdf, error) {
	media, err := constructMedia(operation, mediaKindPDF, value, mimeType)
	return Pdf{media: media}, err
}

func NewImageFromUrl(value string, mimeType *string) (Image, error) {
	media, err := newNativeMediaFromUrl(mediaKindImage, value, mimeType)
	return Image{media: media}, err
}

// NewImageFromFile reads the file now: the value holds its content and its
// base name, never its path.
func NewImageFromFile(value string, mimeType *string) (Image, error) {
	media, err := newNativeMediaFromFile(mediaKindImage, value, mimeType)
	return Image{media: media}, err
}

// NewImageFromFileContent always fails: see errNoEngine.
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

// NewAudioFromFile reads the file now: the value holds its content and its
// base name, never its path.
func NewAudioFromFile(value string, mimeType *string) (Audio, error) {
	media, err := newNativeMediaFromFile(mediaKindAudio, value, mimeType)
	return Audio{media: media}, err
}

// NewAudioFromFileContent always fails: see errNoEngine.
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

// NewVideoFromFile reads the file now: the value holds its content and its
// base name, never its path.
func NewVideoFromFile(value string, mimeType *string) (Video, error) {
	media, err := newNativeMediaFromFile(mediaKindVideo, value, mimeType)
	return Video{media: media}, err
}

// NewVideoFromFileContent always fails: see errNoEngine.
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

// NewPdfFromFile reads the file now: the value holds its content and its
// base name, never its path.
func NewPdfFromFile(value string, mimeType *string) (Pdf, error) {
	media, err := newNativeMediaFromFile(mediaKindPDF, value, mimeType)
	return Pdf{media: media}, err
}

// NewPdfFromFileContent always fails: see errNoEngine.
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

func ImageInput(value Image) Input { return value.media.input(mediaKindImage) }
func AudioInput(value Audio) Input { return value.media.input(mediaKindAudio) }
func VideoInput(value Video) Input { return value.media.input(mediaKindVideo) }
func PdfInput(value Pdf) Input     { return value.media.input(mediaKindPDF) }

func (value Image) BAMLInput() Input { return ImageInput(value) }
func (value Audio) BAMLInput() Input { return AudioInput(value) }
func (value Video) BAMLInput() Input { return VideoInput(value) }
func (value Pdf) BAMLInput() Input   { return PdfInput(value) }

func mediaBAMLType(kind mediaKind) BAMLType {
	return BAMLType{value: &cffi.BamlTy{Ty: &cffi.BamlTy_Media{Media: &cffi.BamlTyMedia{Kind: mediaDescriptorKind(kind)}}}}
}
func ImageBAMLType() BAMLType    { return mediaBAMLType(mediaKindImage) }
func AudioBAMLType() BAMLType    { return mediaBAMLType(mediaKindAudio) }
func VideoBAMLType() BAMLType    { return mediaBAMLType(mediaKindVideo) }
func PdfBAMLType() BAMLType      { return mediaBAMLType(mediaKindPDF) }
func (Image) BAMLType() BAMLType { return ImageBAMLType() }
func (Audio) BAMLType() BAMLType { return AudioBAMLType() }
func (Video) BAMLType() BAMLType { return VideoBAMLType() }
func (Pdf) BAMLType() BAMLType   { return PdfBAMLType() }

func (value Image) Url() (*string, error) { return value.media.access(mediaKindImage, mediaURL) }

// Name is the base name of the file the content was read from, if any.
func (value Image) Name() (*string, error) { return value.media.access(mediaKindImage, mediaName) }
func (value Image) MimeType() (*string, error) {
	return value.media.access(mediaKindImage, mediaMIMEType)
}
func (value Audio) Url() (*string, error) { return value.media.access(mediaKindAudio, mediaURL) }

// Name is the base name of the file the content was read from, if any.
func (value Audio) Name() (*string, error) { return value.media.access(mediaKindAudio, mediaName) }
func (value Audio) MimeType() (*string, error) {
	return value.media.access(mediaKindAudio, mediaMIMEType)
}
func (value Video) Url() (*string, error) { return value.media.access(mediaKindVideo, mediaURL) }

// Name is the base name of the file the content was read from, if any.
func (value Video) Name() (*string, error) { return value.media.access(mediaKindVideo, mediaName) }
func (value Video) MimeType() (*string, error) {
	return value.media.access(mediaKindVideo, mediaMIMEType)
}
func (value Pdf) Url() (*string, error) { return value.media.access(mediaKindPDF, mediaURL) }

// Name is the base name of the file the content was read from, if any.
func (value Pdf) Name() (*string, error)     { return value.media.access(mediaKindPDF, mediaName) }
func (value Pdf) MimeType() (*string, error) { return value.media.access(mediaKindPDF, mediaMIMEType) }

func decodeMedia(value Value, kind mediaKind) (mediaValue, error) {
	unwrapped, err := value.unwrapUnionVariants()
	if err != nil {
		return mediaValue{}, err
	}
	value = unwrapped
	if value.value == nil {
		return mediaValue{}, fmt.Errorf("BAML value is uninitialized")
	}
	var handle *cffi.BamlOutboundHandle
	switch item := value.value.Value.(type) {
	case *cffi.BamlOutboundValue_MediaValue:
		if item.MediaValue == nil {
			return mediaValue{}, fmt.Errorf("BAML media value is empty")
		}
		expected := cffi.MediaTypeEnum(kind)
		if kind == mediaKindPDF {
			expected = cffi.MediaTypeEnum_PDF
		} else if kind == mediaKindVideo {
			expected = cffi.MediaTypeEnum_VIDEO
		}
		if item.MediaValue.Media != expected {
			return mediaValue{}, fmt.Errorf("expected BAML media kind %s, got %s", expected, item.MediaValue.Media)
		}
		mimeType := item.MediaValue.MimeType
		switch encoded := item.MediaValue.Value.(type) {
		case *cffi.BamlValueMedia_Url:
			return constructPortableMedia(mediaFromURL, kind, encoded.Url, mimeType)
		case *cffi.BamlValueMedia_Base64:
			return constructPortableMedia(mediaFromBase64, kind, encoded.Base64, mimeType)
		case *cffi.BamlValueMedia_FileContent:
			// Content read from a file keeps the file's name.
			return constructPortableNamedMedia(kind, encoded.FileContent.GetName(), encoded.FileContent.GetBase64(), mimeType)
		default:
			return mediaValue{}, fmt.Errorf("BAML media value has no content")
		}
	case *cffi.BamlOutboundValue_HandleValue:
		handle = item.HandleValue
	case *cffi.BamlOutboundValue_ClassValue:
		if item.ClassValue == nil || item.ClassValue.Name != mediaClassName(kind) {
			name := ""
			if item.ClassValue != nil {
				name = item.ClassValue.Name
			}
			return mediaValue{}, fmt.Errorf("expected BAML media class %q, got %q", mediaClassName(kind), name)
		}
		if len(item.ClassValue.TypeArgs) != 0 {
			return mediaValue{}, fmt.Errorf("BAML media class %q unexpectedly has %d type arguments", mediaClassName(kind), len(item.ClassValue.TypeArgs))
		}
		if len(item.ClassValue.Fields) != 1 {
			return mediaValue{}, fmt.Errorf("BAML media class %q must contain exactly one _data field, got %d fields", mediaClassName(kind), len(item.ClassValue.Fields))
		}
		field := item.ClassValue.Fields[0]
		if field == nil {
			return mediaValue{}, fmt.Errorf("BAML media class %q has an empty _data field entry", mediaClassName(kind))
		}
		if field.Key != "_data" {
			return mediaValue{}, fmt.Errorf("BAML media class %q expected field _data, got %q", mediaClassName(kind), field.Key)
		}
		if field.Value == nil {
			return mediaValue{}, fmt.Errorf("BAML media class %q field _data has an empty value", mediaClassName(kind))
		}
		encoded, ok := field.Value.Value.(*cffi.BamlOutboundValue_HandleValue)
		if !ok {
			return mediaValue{}, fmt.Errorf("BAML media class %q field _data is not a handle", mediaClassName(kind))
		}
		handle = encoded.HandleValue
	default:
		return mediaValue{}, fmt.Errorf("expected BAML media value, got %T", value.value.Value)
	}
	if handle == nil {
		return mediaValue{}, fmt.Errorf("BAML media class %q is missing its _data handle", mediaClassName(kind))
	}
	media, err := mediaFromOwnedHandle(handle.Key, handle.HandleType, kind)
	runtime.KeepAlive(value.owner)
	return media, err
}

func (value Value) Image() (Image, error) {
	media, err := decodeMedia(value, mediaKindImage)
	return Image{media: media}, err
}
func (value Value) Audio() (Audio, error) {
	media, err := decodeMedia(value, mediaKindAudio)
	return Audio{media: media}, err
}
func (value Value) Video() (Video, error) {
	media, err := decodeMedia(value, mediaKindVideo)
	return Video{media: media}, err
}
func (value Value) Pdf() (Pdf, error) {
	media, err := decodeMedia(value, mediaKindPDF)
	return Pdf{media: media}, err
}
