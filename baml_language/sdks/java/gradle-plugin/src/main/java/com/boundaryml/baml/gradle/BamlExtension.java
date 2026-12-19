package com.boundaryml.baml.gradle;

import org.gradle.api.file.DirectoryProperty;
import org.gradle.api.provider.ListProperty;
import org.gradle.api.provider.Property;

public abstract class BamlExtension {

    public abstract DirectoryProperty getSrcDir();

    public abstract Property<String> getBamlExecutable();

    public abstract Property<String> getOutputType();

    public abstract ListProperty<String> getNativePlatforms();

    public abstract Property<Boolean> getManageDependencies();
}
