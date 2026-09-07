//! A low-poly, WoW-Wrath-of-the-Lich-King-styled humanoid built entirely from
//! Bevy primitives (cuboids, spheres, cylinders).  It is attached as a set of
//! child entities under a physics body, so it inherits the body's transform
//! while the capsule collider keeps doing the actual physics.
//!
//! The signature silhouette — oversized pauldrons, a tabard down the chest and
//! chunky boots — is what sells the "Warcraft human" read at this scale.

use bevy::prelude::*;

/// The colour scheme for one character (armour dye, skin, hair, ...).
#[derive(Clone)]
pub struct HumanStyle {
    pub skin: Color,
    pub hair: Color,
    pub tunic: Color,
    pub tabard: Color,
    pub tabard_trim: Color,
    pub pants: Color,
    pub boots: Color,
    pub metal: Color,
}

impl HumanStyle {
    /// A Stormwind footman: blue-and-gold tabard over leather.
    pub fn stormwind() -> Self {
        Self {
            skin: Color::srgb(0.80, 0.62, 0.48),
            hair: Color::srgb(0.24, 0.15, 0.08),
            tunic: Color::srgb(0.30, 0.30, 0.34),
            tabard: Color::srgb(0.12, 0.24, 0.60),
            tabard_trim: Color::srgb(0.85, 0.68, 0.20),
            pants: Color::srgb(0.28, 0.20, 0.13),
            boots: Color::srgb(0.20, 0.14, 0.09),
            metal: Color::srgb(0.62, 0.64, 0.68),
        }
    }

    /// A hulking ogre boss: sickly green hide, filthy brown rags, iron scraps.
    pub fn ogre() -> Self {
        Self {
            skin: Color::srgb(0.42, 0.55, 0.30),
            hair: Color::srgb(0.14, 0.11, 0.06),
            tunic: Color::srgb(0.34, 0.26, 0.16),
            tabard: Color::srgb(0.30, 0.23, 0.14),
            tabard_trim: Color::srgb(0.45, 0.32, 0.12),
            pants: Color::srgb(0.24, 0.18, 0.11),
            boots: Color::srgb(0.15, 0.11, 0.07),
            metal: Color::srgb(0.35, 0.36, 0.38),
        }
    }

    /// A hostile Defias-style bandit: red bandana and dark leathers.
    pub fn bandit() -> Self {
        Self {
            skin: Color::srgb(0.74, 0.56, 0.44),
            hair: Color::srgb(0.10, 0.09, 0.08),
            tunic: Color::srgb(0.22, 0.20, 0.20),
            tabard: Color::srgb(0.55, 0.13, 0.11),
            tabard_trim: Color::srgb(0.20, 0.20, 0.20),
            pants: Color::srgb(0.18, 0.16, 0.15),
            boots: Color::srgb(0.12, 0.10, 0.09),
            metal: Color::srgb(0.40, 0.40, 0.42),
        }
    }
}

struct Parts {
    skin: Handle<StandardMaterial>,
    hair: Handle<StandardMaterial>,
    tunic: Handle<StandardMaterial>,
    tabard: Handle<StandardMaterial>,
    trim: Handle<StandardMaterial>,
    pants: Handle<StandardMaterial>,
    boots: Handle<StandardMaterial>,
    metal: Handle<StandardMaterial>,
}

fn mat(materials: &mut Assets<StandardMaterial>, color: Color, rough: f32, metallic: f32) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: color,
        perceptual_roughness: rough,
        metallic,
        reflectance: 0.2,
        ..default()
    })
}

/// Attach a humanoid to `parent`.  The model is authored in the parent's local
/// space with the feet near `y = -0.9` (matching a `capsule_y(0.5, 0.4)`
/// collider) and the character *facing -Z*, which is Bevy's forward axis.
pub fn spawn_humanoid(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    parent: Entity,
    style: &HumanStyle,
) {
    let p = Parts {
        skin: mat(materials, style.skin, 0.7, 0.0),
        hair: mat(materials, style.hair, 0.8, 0.0),
        tunic: mat(materials, style.tunic, 0.85, 0.1),
        tabard: mat(materials, style.tabard, 0.8, 0.0),
        trim: mat(materials, style.tabard_trim, 0.5, 0.4),
        pants: mat(materials, style.pants, 0.9, 0.0),
        boots: mat(materials, style.boots, 0.9, 0.0),
        metal: mat(materials, style.metal, 0.35, 0.7),
    };

    // Reusable primitive meshes.
    let head = meshes.add(Sphere::new(0.19));
    let hair = meshes.add(Sphere::new(0.205));
    let pauldron = meshes.add(Sphere::new(0.17));
    let hand = meshes.add(Sphere::new(0.09));
    let neck = meshes.add(Cylinder::new(0.09, 0.12));
    let leg = meshes.add(Cuboid::new(0.2, 0.72, 0.24));
    let boot = meshes.add(Cuboid::new(0.22, 0.16, 0.36));
    let torso = meshes.add(Cuboid::new(0.56, 0.62, 0.34));
    let pelvis = meshes.add(Cuboid::new(0.5, 0.22, 0.3));
    let belt = meshes.add(Cuboid::new(0.58, 0.1, 0.36));
    let buckle = meshes.add(Cuboid::new(0.12, 0.1, 0.04));
    let tabard = meshes.add(Cuboid::new(0.3, 0.66, 0.03));
    let tabard_trim = meshes.add(Cuboid::new(0.34, 0.1, 0.035));
    let arm = meshes.add(Cuboid::new(0.16, 0.5, 0.18));

    // (mesh, material, translation, optional rotation-euler-radians)
    let mut part = |mesh: &Handle<Mesh>,
                    material: &Handle<StandardMaterial>,
                    t: Vec3,
                    rot: Quat| {
        commands.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material.clone()),
            Transform {
                translation: t,
                rotation: rot,
                ..default()
            },
            ChildOf(parent),
        ));
    };

    let id = Quat::IDENTITY;

    // Boots + legs.
    for sx in [-1.0f32, 1.0] {
        part(&boot, &p.boots, Vec3::new(sx * 0.14, -0.82, -0.02), id);
        part(&leg, &p.pants, Vec3::new(sx * 0.14, -0.42, 0.0), id);
    }

    // Pelvis, belt, buckle (buckle sits on the -Z front).
    part(&pelvis, &p.tunic, Vec3::new(0.0, -0.08, 0.0), id);
    part(&belt, &p.boots, Vec3::new(0.0, 0.02, 0.0), id);
    part(&buckle, &p.trim, Vec3::new(0.0, 0.02, -0.18), id);

    // Torso.
    part(&torso, &p.tunic, Vec3::new(0.0, 0.34, 0.0), id);

    // Tabard down the chest, with a trim band.
    part(&tabard, &p.tabard, Vec3::new(0.0, 0.3, -0.175), id);
    part(&tabard_trim, &p.trim, Vec3::new(0.0, 0.52, -0.178), id);

    // Arms, angled slightly outward, with hands.
    for sx in [-1.0f32, 1.0] {
        let tilt = Quat::from_rotation_z(sx * 0.12);
        part(&arm, &p.tunic, Vec3::new(sx * 0.38, 0.28, 0.0), tilt);
        part(&hand, &p.skin, Vec3::new(sx * 0.42, 0.02, 0.0), id);
        // Oversized WoW pauldrons.
        part(&pauldron, &p.metal, Vec3::new(sx * 0.4, 0.6, 0.0), id);
    }

    // Neck + head + hair.
    part(&neck, &p.skin, Vec3::new(0.0, 0.68, 0.0), id);
    part(&head, &p.skin, Vec3::new(0.0, 0.82, 0.0), id);
    // Hair as a squashed cap pushed slightly back (+Z, away from the face).
    commands.spawn((
        Mesh3d(hair.clone()),
        MeshMaterial3d(p.hair.clone()),
        Transform {
            translation: Vec3::new(0.0, 0.86, 0.03),
            scale: Vec3::new(1.0, 0.85, 1.0),
            ..default()
        },
        ChildOf(parent),
    ));
}
