package baml_sdk.baml.media;

import baml_bridge.BamlFfi;
import baml_bridge.BamlHandle;
import baml_bridge.BamlMedia;

public final class Audio implements BamlMedia {
    public static final String FQN = "baml.media.Audio";
    private static final int KIND = 2;
    private static final int HANDLE_TYPE = BamlHandle.ADT_MEDIA_AUDIO;
    private static final String[] FROM_FILE_NAMES = {"file", "mime_type"};

    private final BamlHandle handle;

    private Audio(BamlHandle handle) {
        this.handle = handle;
    }

    public static Audio fromHandle(BamlHandle handle) {
        return new Audio(handle);
    }

    public static Audio from_url(String url) {
        return from_url(url, null);
    }

    public static Audio from_url(String url, String mimeType) {
        return new Audio(BamlHandle.mediaFromUrl(KIND, HANDLE_TYPE, url, mimeType));
    }

    public static Audio from_file(String path) {
        return from_file(path, null);
    }

    public static Audio from_file(String path, String mimeType) {
        return (Audio)
                BamlFfi.callSync(
                        "baml.media.Audio.from_file",
                        FROM_FILE_NAMES,
                        new Object[] {path, mimeType});
    }

    public static Audio from_file_content(String file, String base64) {
        return from_file_content(file, base64, null);
    }

    public static Audio from_file_content(String file, String base64, String mimeType) {
        return new Audio(
                BamlHandle.mediaFromFileContent(KIND, HANDLE_TYPE, file, base64, mimeType));
    }

    public static Audio from_base64(String base64) {
        return from_base64(base64, null);
    }

    public static Audio from_base64(String base64, String mimeType) {
        return new Audio(BamlHandle.mediaFromBase64(KIND, HANDLE_TYPE, base64, mimeType));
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
