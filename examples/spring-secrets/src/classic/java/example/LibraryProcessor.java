package example;

import org.springframework.boot.SpringApplication;
import org.springframework.boot.env.EnvironmentPostProcessor;
import org.springframework.core.env.ConfigurableEnvironment;

public final class LibraryProcessor implements EnvironmentPostProcessor {
    @Override public void postProcessEnvironment(ConfigurableEnvironment env, SpringApplication app) {
        CompatibilityProbe.lookup(env);
    }
}
