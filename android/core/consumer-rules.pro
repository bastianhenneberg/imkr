# JNA (no consumer rules in its AAR) reflects on its own classes and on Structure subclasses.
-keep class com.sun.jna.** { *; }
-keep class * extends com.sun.jna.Structure { *; }
# UniFFI's generated bindings (package uniffi.imkr_mobile) are called through JNA.
-keep class uniffi.imkr_mobile.** { *; }
-dontwarn java.awt.**
