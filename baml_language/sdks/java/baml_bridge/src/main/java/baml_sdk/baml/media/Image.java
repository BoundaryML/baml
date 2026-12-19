package baml_sdk.baml.media;

import baml_bridge.BamlFfi;
import baml_bridge.BamlHandle;
import baml_bridge.BamlMedia;

public final class Image implements BamlMedia {
    public static final String FQN = "baml.media.Image";
    private static final int KIND = 1;
    private static final int HANDLE_TYPE = BamlHandle.ADT_MEDIA_IMAGE;
    private static final String[] FROM_FILE_NAMES = {"file", "mime_type"};

    private final BamlHandle handle;

    private Image(BamlHandle handle) {
        this.handle = handle;
    }

    public static Image fromHandle(BamlHandle handle) {
        return new Image(handle);
    }

    public static Image from_url(String url) {
        return from_url(url, null);
    }

    public static Image from_url(String url, String mimeType) {
        return new Image(BamlHandle.mediaFromUrl(KIND, HANDLE_TYPE, url, mimeType));
    }

    public static Image from_file(String path) {
        return from_file(path, null);
    }

    public static Image from_file(String path, String mimeType) {
        return (Image)
                BamlFfi.callSync(
                        "baml.media.Image.from_file",
                        FROM_FILE_NAMES,
                        new Object[] {path, mimeType});
    }

    public static Image from_file_content(String file, String base64) {
        return from_file_content(file, base64, null);
    }

    public static Image from_file_content(String file, String base64, String mimeType) {
        return new Image(
                BamlHandle.mediaFromFileContent(KIND, HANDLE_TYPE, file, base64, mimeType));
    }

    public static Image from_base64(String base64) {
        return from_base64(base64, null);
    }

    public static Image from_base64(String base64, String mimeType) {
        return new Image(BamlHandle.mediaFromBase64(KIND, HANDLE_TYPE, base64, mimeType));
    }

    public String url() {
        return handle.mediaUrl();
    }

    public String name() {
        return handle.mediaName();
    }

    public String mime_type() {
        return handle.mediaMimeType();
    }

    @Override
    public BamlHandle bamlHandle() {
        return handle;
    }

    @Override
    public String bamlFqn() {
        return FQN;
    }
}
