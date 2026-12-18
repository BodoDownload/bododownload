import java.util.Properties
import groovy.json.JsonSlurper

plugins {
    id("com.android.application")
}

val nativeRoot = file("../../../../crates/slint-app")
val config = JsonSlurper().parse(file("../../../tauri.conf.json")) as Map<*, *>
val releaseName = providers.gradleProperty("bodoVersion").getOrElse(config["version"] as String)
val (major, minor, patch) = releaseName.split(".").map(String::toInt)
require(major in 0..2100 && minor in 0..999 && patch in 0..999 && major * 1_000_000L + minor * 1000 + patch <= 2_100_000_000L)

// The release (upload) key, from key.properties beside this file (gitignored; the release workflow
// writes it from secrets and deletes it afterwards). Without the file the release build stays
// unsigned, so a stray release build can never pass for a shippable one (docs/release.md).
val keyProperties = Properties().apply {
    val propFile = file("key.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

android {
    compileSdk = 36
    sourceSets.getByName("main") {
        java.setSrcDirs(listOf(nativeRoot.resolve("mobile/android")))
        jniLibs.setSrcDirs(listOf(layout.buildDirectory.dir("slint/jniLibs")))
    }
    flavorDimensions += "abi"
    productFlavors { create("universal") { dimension = "abi" } }
    // CI signs every test build with the same debug key, so a new test APK installs over the
    // last one and keeps its data. Without it, Gradle's own debug key is new on each runner.
    val testKeystore = System.getenv("BODODOWNLOAD_DEBUG_KEYSTORE")?.let { file(it) }?.takeIf { it.isFile }
    if (testKeystore != null) {
        signingConfigs {
            create("test") {
                storeFile = testKeystore
                storePassword = "android"
                keyAlias = "androiddebugkey"
                keyPassword = "android"
            }
        }
    }
    if (keyProperties.getProperty("storeFile") != null) {
        signingConfigs {
            create("release") {
                storeFile = file(keyProperties.getProperty("storeFile"))
                storePassword = keyProperties.getProperty("storePassword")
                keyAlias = keyProperties.getProperty("keyAlias")
                keyPassword = keyProperties.getProperty("keyPassword")
            }
        }
    }
    namespace = "com.bododownload.client"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        manifestPlaceholders["appLabel"] = "@string/app_name"
        applicationId = "com.bododownload.client"
        minSdk = 24
        targetSdk = 36
        versionCode = major * 1_000_000 + minor * 1000 + patch
        versionName = releaseName
    }
    buildTypes {
        getByName("debug") {
            if (System.getenv("BODO_TESTER") == "true") {
                applicationIdSuffix = ".dev"
                versionNameSuffix = "-dev"
                manifestPlaceholders["appLabel"] = "BodoDownload Dev"
            }
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            signingConfigs.findByName("test")?.let { signingConfig = it }
            packaging {
                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            signingConfigs.findByName("release")?.let { signingConfig = it }
            optimization {
               enable = true
            }
            proguardFiles(
                *fileTree(".") {
                  include("**/*.pro")
                  exclude("build/**")
                }.files.toTypedArray()
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
}
