package baml_sdk.baml.media;

import baml_bridge.BamlFfi;
import baml_bridge.BamlHandle;
import baml_bridge.BamlMedia;

public final class Video implements BamlMedia {
    public static final String FQN = "baml.media.Video";
    private static final int KIND = 4;
    private static final int HANDLE_TYPE = BamlHandle.ADT_MEDIA_VIDEO;
    private static final String[] FROM_FILE_NAMES = {"file", "mime_type"};

    private final BamlHandle handle;

    private Video(BamlHandle handle) {
        this.handle = handle;
    }

    public static Video fromHandle(BamlHandle handle) {
        return new Video(handle);
    }

    public static Video from_url(String url) {
        return from_url(url, null);
    }

    public static Video from_url(String url, String mimeType) {
        return new Video(BamlHandle.mediaFromUrl(KIND, HANDLE_TYPE, url, mimeType));
    }

    public static Video from_file(String path) {
        return from_file(path, null);
    }

    public static Video from_file(String path, String mimeType) {
        return (Video)
                BamlFfi.callSync(
                        "baml.media.Video.from_file",
                        FROM_FILE_NAMES,
                        new Object[] {path, mimeType});
    }

    public static Video from_file_content(String file, String base64) {
        return from_file_content(file, base64, null);
    }

    public static Video from_file_content(String file, String base64, String mimeType) {
        return new Video(
                BamlHandle.mediaFromFileContent(KIND, HANDLE_TYPE, file, base64, mimeType));
    }

    public static Video from_base64(String base64) {
        return from_base64(base64, null);
    }

    public static Video from_base64(String base64, String mimeType) {
        return new Video(BamlHandle.mediaFromBase64(KIND, HANDLE_TYPE, base64, mimeType));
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
