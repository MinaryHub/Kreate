# Keep KreateActivity and all JNI-invoked / native methods intact under R8.
-keep class com.minaryhub.kreate.KreateActivity {
    public *;
    private static native *;
}
