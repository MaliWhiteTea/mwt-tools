# Called from Rust by name.
-keep class com.maliwhitetea.mwttools.Native { *; }
-keep class * implements com.maliwhitetea.mwttools.Native$Callbacks { *; }
-keep interface com.maliwhitetea.mwttools.Native$Callbacks { *; }
