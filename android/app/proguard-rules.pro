# UniFFI's bindings reach the native library through JNA, which finds classes and fields by reflection.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class io.github.defvs.sazanami.ffi.** { *; }
-dontwarn java.awt.**
# The JNI entry of the native library (NativeContext.init) is found by name.
-keep class io.github.defvs.sazanami.core.NativeContext { native <methods>; }
