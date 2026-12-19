// IntelliJ에서 이 파일의 main을 실행한다. 다른 변수와 실제 값은 출력하지 않는다.
public final class EnvProbe {
    public static void main(String[] args) {
        String value = System.getenv("DEVSWITCH_P2_JAVA_DEMO");
        String status = value == null ? "absent"
                : value.isEmpty() ? "empty"
                : value.equals("devswitch-check") ? "received" : "different";
        System.out.println("DevSwitch probe: " + status);
    }
}
