import groovy.json.JsonSlurper
import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// The signing key lives outside the repository. Without it, only debug builds
// can be installed.
val signing = Properties().apply {
    val file = File(System.getProperty("user.home"), ".config/mwt-tools-android/keystore.properties")
    if (file.isFile) file.inputStream().use(::load)
}

// One version number for the computer and the phone.
val version = (JsonSlurper().parse(rootDir.resolve("../package.json")) as Map<*, *>)["version"] as String

android {
    namespace = "com.maliwhitetea.mwttools"
    compileSdk = 36
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "com.maliwhitetea.mwttools"
        minSdk = 31
        targetSdk = 36
        // 1.2.3 becomes 10203.
        versionCode = version.split(".").fold(0) { code, part -> code * 100 + part.toInt() }
        versionName = version
        ndk { abiFilters += "arm64-v8a" }
    }

    signingConfigs {
        if (signing.containsKey("storeFile")) create("release") {
            storeFile = file(signing.getProperty("storeFile"))
            storePassword = signing.getProperty("storePassword")
            keyAlias = signing.getProperty("keyAlias")
            keyPassword = signing.getProperty("storePassword")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release")
        }
    }

    buildFeatures { compose = true }
}

/** Builds the Rust part with the NDK's compiler. */
val buildRust by tasks.registering(Exec::class) {
    val rust = rootDir.resolve("rust")
    val ndk = androidComponents.sdkComponents.ndkDirectory
    val out = layout.projectDirectory.dir("src/main/jniLibs/arm64-v8a")
    inputs.dir(rust.resolve("src"))
    inputs.dir(rootDir.resolve("../link/src"))
    inputs.files(rust.resolve("Cargo.toml"), rust.resolve("Cargo.lock"), rootDir.resolve("../link/Cargo.toml"))
    // Only set by tests, see link/src/update.rs.
    inputs.property("updateKey", System.getenv("MWT_UPDATE_KEY") ?: "")
    outputs.dir(out)
    workingDir = rust
    doFirst {
        val bin = ndk.get().asFile.resolve("toolchains/llvm/prebuilt").listFiles()!!.first().resolve("bin")
        val clang = bin.resolve("aarch64-linux-android31-clang").path
        environment("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER", clang)
        environment("CC_aarch64_linux_android", clang)
        environment("AR_aarch64_linux_android", bin.resolve("llvm-ar").path)
        // Keep the builder's home folder out of the app.
        environment("RUSTFLAGS", "--remap-path-prefix=${System.getProperty("user.home")}=/build")
    }
    commandLine("cargo", "build", "--release", "--target", "aarch64-linux-android")
    doLast {
        copy {
            from(rust.resolve("target/aarch64-linux-android/release/libmwt.so"))
            into(out)
        }
    }
}
tasks.named("preBuild") { dependsOn(buildRust) }

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.12.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.12.4")
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")
}
