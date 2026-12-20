package local.secrets;

import java.util.function.Supplier;
import org.springframework.core.env.Environment;

/** One lookup, no Spring Boot dependency and no registration in the Environment. */
public final class SecretResolver {
    private SecretResolver() {}

    public static String resolve(Environment env, String property, String source,
                                 Supplier<String> keychain) {
        if ("environment".equals(source)) {
            return env.getProperty(property);
        }
        if (!"keychain".equals(source)) {
            throw new IllegalStateException("Unknown secret source");
        }
        // Local-only policy, not caller authentication. Do not opt in via a mixed profile.
        String[] profiles = env.getActiveProfiles();
        if (profiles.length != 1 || !"local".equals(profiles[0])) {
            throw new IllegalStateException("Keychain requires the local profile only");
        }
        String value;
        try {
            value = keychain.get();
        } catch (RuntimeException ignored) {
            // Provider messages (and chained exceptions) may contain sensitive data.
            throw new IllegalStateException("Keychain lookup failed");
        }
        if (value == null || value.codePoints().allMatch(Character::isWhitespace)) {
            throw new IllegalStateException("Keychain returned no value");
        }
        return value;
    }
}
