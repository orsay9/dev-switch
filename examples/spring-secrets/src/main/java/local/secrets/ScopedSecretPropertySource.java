package local.secrets;

import java.util.function.Supplier;
import org.springframework.core.env.ConfigurableEnvironment;
import org.springframework.core.env.MutablePropertySources;
import org.springframework.core.env.PropertySource;

/** Single-threaded bootstrap only. Exposes one placeholder until close(). */
public final class ScopedSecretPropertySource extends PropertySource<Object> implements AutoCloseable {
    private final MutablePropertySources sources;
    private final String key;
    private String value;

    private ScopedSecretPropertySource(MutablePropertySources sources, String key, String value) {
        // Keep the secret out of getSource() and Spring's diagnostic toString().
        super("scopedSecret:" + key, new Object());
        this.sources = sources;
        this.key = key;
        this.value = value;
    }

    /** Resolve one property and reject higher-priority overrides or unintended defaults. */
    public static String resolve(ConfigurableEnvironment environment, String property,
                                 String key, Supplier<String> provider) {
        try (ScopedSecretPropertySource scope = open(environment, key, provider)) {
            String resolved;
            try {
                resolved = environment.getProperty(property);
            } catch (RuntimeException ignored) {
                throw new IllegalStateException("Secret property resolution failed");
            }
            if (!scope.value.equals(resolved)) {
                throw new IllegalStateException("Secret property missing or overridden");
            }
            return resolved;
        }
    }

    public static ScopedSecretPropertySource open(ConfigurableEnvironment environment,
                                                  String key, Supplier<String> provider) {
        if (key == null || !key.matches("[A-Za-z_][A-Za-z0-9_]*")) {
            throw new IllegalArgumentException("Invalid placeholder name");
        }
        MutablePropertySources sources = environment.getPropertySources();
        if (sources.contains("scopedSecret:" + key) || environment.containsProperty(key)) {
            throw new IllegalStateException("Secret placeholder already defined");
        }
        String value;
        try {
            value = provider.get();
        } catch (RuntimeException ignored) {
            // Provider exceptions may contain sensitive material.
            throw new IllegalStateException("Secret provider unavailable");
        }
        if (value == null || value.codePoints().allMatch(Character::isWhitespace) || value.contains("${")) {
            throw new IllegalStateException("Missing or unsupported secret");
        }
        ScopedSecretPropertySource scope = new ScopedSecretPropertySource(sources, key, value);
        sources.addFirst(scope);
        return scope;
    }

    @Override public String getProperty(String name) {
        return key.equals(name) ? value : null;
    }

    @Override public void close() {
        value = null;
        if (sources.get(getName()) == this) {
            sources.remove(getName());
        }
    }
}
