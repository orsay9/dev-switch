package example;

import java.nio.file.Files;
import java.nio.file.Paths;

// Exchange only a public code-signing requirement, never a Keychain item.
public class Identity {
    static { System.loadLibrary("identity"); }
    static native byte[] requirement();
    static native boolean matches(byte[] requirement);

    public static void main(String[] args) throws Exception {
        Files.write(Paths.get(args[0]), requirement());
    }
}

class OtherApp {
    public static void main(String[] args) throws Exception {
        if (!Identity.matches(Files.readAllBytes(Paths.get(args[0]))))
            throw new AssertionError("Different signing identity or invalid signature");
        System.out.println("PASS: JVM B satisfies JVM A's designated requirement");
    }
}
