package example;

import java.util.Map;
import java.util.UUID;
import local.secrets.ScopedSecretPropertySource;
import org.springframework.boot.SpringApplication;
import org.springframework.boot.WebApplicationType;
import org.springframework.boot.context.config.ConfigDataEnvironmentPostProcessor;
import org.springframework.boot.env.EnvironmentPostProcessor;
import org.springframework.core.Ordered;
import org.springframework.core.env.ConfigurableEnvironment;
import org.springframework.core.env.MapPropertySource;
import org.springframework.core.env.StandardEnvironment;

/** Synthetic Boot application. No Keychain, network or company dependencies. */
public final class Probe {
    private static final String KEY = "VAULT_ACCESS_TOKEN";
    private static final String TOKEN = UUID.randomUUID().toString();
    private static final int ORDER = ConfigDataEnvironmentPostProcessor.ORDER + 10;

    private static void check(boolean ok) {
        if (!ok) throw new AssertionError("Secret scope invariant failed");
    }

    private static ConfigurableEnvironment isolated() {
        var env = new StandardEnvironment();
        env.getPropertySources().remove(StandardEnvironment.SYSTEM_ENVIRONMENT_PROPERTY_SOURCE_NAME);
        env.getPropertySources().remove(StandardEnvironment.SYSTEM_PROPERTIES_PROPERTY_SOURCE_NAME);
        return env;
    }

    private static ScopedSecretPropertySource open(ConfigurableEnvironment env) {
        return ScopedSecretPropertySource.open(env, KEY, () -> TOKEN);
    }

    public static final class Before implements EnvironmentPostProcessor, Ordered {
        public int getOrder() { return ORDER; }
        public void postProcessEnvironment(ConfigurableEnvironment env, SpringApplication app) {
            if (env.matchesProfiles("local") && env.matchesProfiles("standalone")) open(env);
        }
    }

    public static final class Library implements EnvironmentPostProcessor, Ordered {
        public int getOrder() { return ORDER + 1; }
        public void postProcessEnvironment(ConfigurableEnvironment env, SpringApplication app) {
            if (!env.matchesProfiles("local")) return;
            String token = env.matchesProfiles("standalone")
                ? env.getProperty("vault-config.token")
                : ScopedSecretPropertySource.resolve(env, "vault-config.token", KEY, () -> TOKEN);
            check(TOKEN.equals(token));
            env.getPropertySources().addLast(
                new MapPropertySource("mockResult", Map.of("probe.success", true)));
        }
    }

    public static final class After implements EnvironmentPostProcessor, Ordered {
        public int getOrder() { return ORDER + 2; }
        public void postProcessEnvironment(ConfigurableEnvironment env, SpringApplication app) {
            if (env.matchesProfiles("local") && env.matchesProfiles("standalone")) {
                var scope = (ScopedSecretPropertySource) env.getPropertySources().get("scopedSecret:" + KEY);
                scope.close();
            }
            check(!env.containsProperty(KEY));
        }
    }

    private static void run(String profile) {
        var app = new SpringApplication(Probe.class);
        app.setWebApplicationType(WebApplicationType.NONE);
        app.setEnvironment(isolated());
        app.setLogStartupInfo(false);
        app.setBannerMode(org.springframework.boot.Banner.Mode.OFF);
        try (var context = app.run("--spring.profiles.active=" + profile,
                "--spring.config.location=optional:classpath:/")) {
            var env = context.getEnvironment();
            check(env.containsProperty("probe.success") == env.matchesProfiles("local"));
            check(!env.containsProperty(KEY));
            check(!TOKEN.equals(System.getenv(KEY)) && !TOKEN.equals(System.getProperty(KEY)));
        }
        System.out.println("PASS: " + profile);
    }

    private static void rejected(Runnable operation) {
        try {
            operation.run();
            throw new AssertionError("Expected rejection");
        } catch (IllegalStateException expected) {
            check(!expected.toString().contains(TOKEN) && expected.getCause() == null);
        }
    }

    public static void main(String[] args) {
        var env = isolated();
        rejected(() -> ScopedSecretPropertySource.open(env, KEY, () -> null));
        rejected(() -> ScopedSecretPropertySource.open(env, KEY, () -> { throw new IllegalStateException(TOKEN); }));
        rejected(() -> {
            try (var scope = open(env)) {
                check(!scope.toString().contains(TOKEN) && scope.getProperty("OTHER") == null);
                rejected(() -> open(env));
                throw new IllegalStateException("Mock consumer failure");
            }
        });
        check(!env.containsProperty(KEY));
        env.getPropertySources().addFirst(new MapPropertySource("override", Map.of("vault-config.token", "other")));
        rejected(() -> ScopedSecretPropertySource.resolve(env, "vault-config.token", KEY, () -> TOKEN));
        check(!env.containsProperty(KEY));
        env.getPropertySources().addLast(new MapPropertySource("existing", Map.of(KEY, "existing")));
        rejected(() -> open(env));
        check("existing".equals(env.getProperty(KEY)));
        System.out.println("PASS: denial, conflicts and exceptional cleanup");
        run("local");
        run("local,standalone");
        run("other");
    }
}
