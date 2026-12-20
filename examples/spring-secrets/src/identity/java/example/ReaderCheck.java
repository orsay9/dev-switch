package example;

import local.secrets.MacKeychainSupplier;

public class ReaderCheck {
    public static void main(String[] args) {
        if (!"가상 값".equals(new MacKeychainSupplier("fixture", "ok").get()))
            throw new AssertionError("UTF-8 read failed");
        for (String account : new String[]{"duplicate", "missing", "wrong", "deny"}) {
            try {
                new MacKeychainSupplier("fixture", account).get();
                throw new AssertionError("Unexpected read");
            } catch (IllegalStateException expected) {
                // Missing, ambiguous, mismatched and denied reads must fail closed.
            }
        }
        System.out.println("PASS: mock JNI query, UTF-8, duplicate, missing, mismatch, denial");
    }
}
