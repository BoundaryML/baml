package baml_sdk.baml.media;

import baml_bridge.BamlFfi;
import baml_bridge.BamlHandle;
import baml_bridge.BamlMedia;

public final class Pdf implements BamlMedia {
    public static final String FQN = "baml.media.Pdf";
    private static final int KIND = 3;
    private static final int HANDLE_TYPE = BamlHandle.ADT_MEDIA_PDF;
    private static final String[] FROM_FILE_NAMES = {"file", "mime_type"};

    private final BamlHandle handle;

    private Pdf(BamlHandle handle) {
        this.handle = handle;
    }

    public static Pdf fromHandle(BamlHandle handle) {
        return new Pdf(handle);
    }

    public static Pdf from_url(String url) {
        return from_url(url, null);
    }

    public static Pdf from_url(String url, String mimeType) {
        return new Pdf(BamlHandle.mediaFromUrl(KIND, HANDLE_TYPE, url, mimeType));
    }

    public static Pdf from_file(String path) {
        return from_file(path, null);
    }

    public static Pdf from_file(String path, String mimeType) {
        return (Pdf)
                BamlFfi.callSync(
                        "baml.media.Pdf.from_file",
                        FROM_FILE_NAMES,
                        new Object[] {path, mimeType});
    }

    public static Pdf from_file_content(String file, String base64) {
        return from_file_content(file, base64, null);
    }

    public static Pdf from_file_content(String file, String base64, String mimeType) {
        return new Pdf(
                BamlHandle.mediaFromFileContent(KIND, HANDLE_TYPE, file, base64, mimeType));
    }

    public static Pdf from_base64(String base64) {
        return from_base64(base64, null);
    }

    public static Pdf from_base64(String base64, String mimeType) {
        return new Pdf(BamlHandle.mediaFromBase64(KIND, HANDLE_TYPE, base64, mimeType));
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
