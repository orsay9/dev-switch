package example;

import java.util.Collections;
import java.util.UUID;
import java.util.function.Supplier;
import local.secrets.SecretResolver;
import local.secrets.ScopedSecretPropertySource;
import org.springframework.boot.SpringApplication;
import org.springframework.boot.SpringBootVersion;
import org.springframework.boot.WebApplicationType;
import org.springframework.context.ConfigurableApplicationContext;
import org.springframework.core.env.ConfigurableEnvironment;
import org.springframework.core.env.MapPropertySource;
import org.springframework.core.env.StandardEnvironment;

/** Exercises the real Boot startup hook with synthetic data, no Vault calls; real supplier only with explicit opt-in. */
public final class CompatibilityProbe {
    private static final String PROPERTY = "vault-config.token";
    private static final String SOURCE = "vault-config.token-source";
    private static final String KEY = "VAULT_ACCESS_TOKEN";
    private static final String LEGACY = UUID.randomUUID().toString();
    private static final String SECRET = UUID.randomUUID().toString();
    private static int lookups;
    private static Supplier<String> keychainProvider;

    private static StandardEnvironment isolated() {
        StandardEnvironment env = new StandardEnvironment();
        // Boot 2.0 inserts its random source relative to these names.
        for (String name : new String[]{StandardEnvironment.SYSTEM_PROPERTIES_PROPERTY_SOURCE_NAME,
                                        StandardEnvironment.SYSTEM_ENVIRONMENT_PROPERTY_SOURCE_NAME}) {
            env.getPropertySources().replace(name, new MapPropertySource(name, Collections.emptyMap()));
        }
        return env;
    }

    private static void check(boolean success) {
        if (!success) throw new AssertionError("Credential selection failed");
    }

    private static void put(ConfigurableEnvironment env, String name, String value) {
        env.getPropertySources().addFirst(
            new MapPropertySource(name, Collections.<String, Object>singletonMap(name, value)));
    }

    // This is the part an existing library can call inside postProcessEnvironment.
    static void lookup(ConfigurableEnvironment env) {
        String source = env.getProperty(SOURCE, "environment");
        if (keychainProvider != null) {
            String token = SecretResolver.resolve(env, PROPERTY, source, keychainProvider);
            check(!token.isEmpty());
            check(!env.containsProperty(KEY));
            check(!token.equals(System.getenv(KEY)) && !token.equals(System.getProperty(KEY)));
            lookups++;
            return;
        }
        String token = SecretResolver.resolve(env, PROPERTY, source, () -> {
            if (!"keychain".equals(source)) throw new AssertionError("Unexpected provider call");
            return SECRET;
        });
        check(("keychain".equals(source) ? SECRET : LEGACY).equals(token));
        check(!SECRET.equals(env.getProperty(KEY)));
        lookups++;
    }

    private static void run(boolean keychain, boolean legacy) {
        StandardEnvironment env = isolated();
        env.setActiveProfiles("local");
        if (keychain) put(env, SOURCE, "keychain");
        if (legacy) put(env, KEY, LEGACY);
        SpringApplication app = new SpringApplication(CompatibilityProbe.class);
        app.setEnvironment(env);
        app.setWebApplicationType(WebApplicationType.NONE);
        app.setLogStartupInfo(false);
        app.setBannerMode(org.springframework.boot.Banner.Mode.OFF);
        int before = lookups;
        try (ConfigurableApplicationContext context = app.run("--spring.config.location=classpath:/")) {
            check(lookups == before + 1);
            check(!SECRET.equals(context.getEnvironment().getProperty(KEY)));
            check(!SECRET.equals(System.getProperty(KEY)) && !SECRET.equals(System.getenv(KEY)));
        }
    }

    private static void reject(StandardEnvironment env, String source, Supplier<String> provider) {
        try {
            SecretResolver.resolve(env, PROPERTY, source, provider);
            throw new AssertionError("Insecure fallback");
        } catch (IllegalStateException expected) {
            check(expected.getCause() == null && !expected.toString().contains(SECRET));
        }
    }

    public static void main(String[] args) {
        String account = System.getProperty("probe.account");
        if (account != null) {
            check(account.matches("[0-9a-f]{64}"));
            keychainProvider = new local.secrets.MacKeychainSupplier("app.devswitch.demo.secret.v1", account);
            run(true, false);
            System.out.println("PASS: direct Keychain lookup (no Vault request)");
            return;
        }
        run(false, true); // original YAML placeholder, no mode configured
        run(true, false); // no OS token required
        run(true, true);  // stale environment value must not win
        StandardEnvironment env = isolated();
        env.setActiveProfiles("local");
        put(env, "sample.token", "${SAMPLE_TOKEN}");
        check(SECRET.equals(ScopedSecretPropertySource.resolve(env, "sample.token",
            "SAMPLE_TOKEN", () -> SECRET)));
        check(!env.containsProperty("SAMPLE_TOKEN"));
        put(env, PROPERTY, LEGACY);
        reject(env, "keychain", () -> { throw new IllegalStateException(SECRET); });
        reject(env, "keychain", () -> null);
        reject(env, "keychain", () -> "  ");
        Supplier<String> forbidden = () -> { throw new AssertionError("Unexpected access"); };
        reject(env, "typo", forbidden);
        env.setActiveProfiles("local", "prod");
        reject(env, "keychain", forbidden);
        env.setActiveProfiles("prod");
        reject(env, "keychain", forbidden);
        check(LEGACY.equals(SecretResolver.resolve(env, PROPERTY, "environment", forbidden)));
        System.out.println("PASS Java " + System.getProperty("java.version") + " / Boot "
            + SpringBootVersion.getVersion() + ": legacy, provider, conflict, denial, profiles");
    }
}
