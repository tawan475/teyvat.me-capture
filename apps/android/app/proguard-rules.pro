# SPDX-License-Identifier: MIT
# Copyright (c) 2026 tawan475

# Names stay: the app is open source, and crash.txt is read by people.
-dontobfuscate
-keepattributes SourceFile,LineNumberTable

# Called from Rust by name (native/src/lib.rs, wish_sync.rs). The other way
# round, `external fun`s are kept by the default rules.
-keep class me.teyvat.app.WishTrackerBridge {
    public static java.lang.String call(java.lang.String, java.lang.String, java.lang.String);
}
