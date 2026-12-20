package local.secrets;

import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.function.Supplier;

/** The consuming JVM calls Security.framework itself. Load only on explicit use. */
public final class MacKeychainSupplier implements Supplier<String> {
    private final String service;
    private final String account;

    public MacKeychainSupplier(String service, String account) {
        this.service = service;
        this.account = account;
    }

    private static native byte[] read(String service, String account);

    @Override public String get() {
        if (service == null || service.isEmpty() || account == null || account.isEmpty())
            throw new IllegalArgumentException("Missing Keychain address");
        System.loadLibrary("localkeychain");
        byte[] bytes = read(service, account);
        if (bytes == null) throw new IllegalStateException("Keychain lookup failed");
        try {
            return StandardCharsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(bytes)).toString();
        } catch (CharacterCodingException ignored) {
            throw new IllegalStateException("Invalid Keychain value");
        } finally {
            Arrays.fill(bytes, (byte) 0);
        }
    }
}
