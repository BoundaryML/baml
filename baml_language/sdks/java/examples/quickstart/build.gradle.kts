plugins {
    java
    application
    id("com.boundaryml.baml") version "0.15.1-nightly.20260723.g"
}

repositories {
    mavenCentral()
}

tasks.withType<JavaCompile> {
    options.release.set(17)
}

application {
    mainClass.set("quickstart.Main")
}
