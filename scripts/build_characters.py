# Build the Fyrox client's character / monster / prop GLBs from the Quaternius
# packs (unzipped Standard tiers):
#   Universal Animation Library, Universal Base Characters,
#   Bestiary - Dungeon Monsters Kit, Fantasy Props MegaKit.
#
# All characters share the UE-mannequin skeleton, so the chosen UAL clips are
# pushed as NLA tracks onto each character's armature and exported as named
# glTF animations (one self-contained GLB per character). Textures are capped
# at 1024 px (512 for props) to keep the APK small.
#
# Usage (from the repo root):
#   QUATERNIUS_DIR=/path/to/unzipped/packs \
#     ~/Documents/blender-5.2.1-linux-x64/blender -b --python scripts/build_characters.py
# Writes fyrox-client/data/characters/*.glb and fyrox-client/data/props/*.glb.
import bpy, glob, os

SRC = os.environ["QUATERNIUS_DIR"].rstrip("/") + "/"
OUT = os.path.join(os.getcwd(), "fyrox-client/data/")


def find(pattern):
    hits = glob.glob(SRC + pattern, recursive=True)
    if not hits:
        raise SystemExit(f"not found under {SRC}: {pattern}")
    return hits[0]


UAL = find("**/Unreal-Godot/UAL1_Standard.glb")
BASE = find("**/Base Characters/Godot - UE/")
HAIR = find("**/Hairstyles/Rigged to Head Bone/glTF (Godot -Unreal)/")
MONSTERS = find("**/Exports/GLB (Godot-Unreal)/")
PROPS = find("**/Exports/glTF/Coin_Pile.gltf").rsplit("/", 1)[0] + "/"

# Must match the clip constants in fyrox-client/game/src/actors.rs.
CLIPS = ["Idle_Loop", "Walk_Loop", "Jog_Fwd_Loop", "Sprint_Loop", "Sword_Attack", "Punch_Jab",
         "Spell_Simple_Idle_Loop", "Spell_Simple_Shoot", "Hit_Chest", "Death01", "Jump_Loop", "Roll"]

# Output name -> [body, extra meshes skinned to the same Head bone...]
CHARACTERS = {
    "player_male": [BASE + "Superhero_Male_FullBody.gltf",
                    HAIR + "Hair_SimpleParted.gltf", HAIR + "Eyebrows_Regular.gltf"],
    "imp": [MONSTERS + "Imp.glb"],
    "puglin": [MONSTERS + "Puglin.glb"],
}

# Output name -> prop source.
PROP_FILES = {"coins": "Coin_Pile", "potion": "Potion_1", "dummy": "Dummy",
              "sword": "Sword_Bronze"}


def import_gltf(path):
    before = set(bpy.data.objects)
    bpy.ops.import_scene.gltf(filepath=path)
    return [o for o in bpy.data.objects if o not in before]


def cap_textures(px):
    for im in bpy.data.images:
        if im.size[0] > px:
            im.scale(px, max(1, im.size[1] * px // im.size[0]))


def build_character(name, files):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    lib = import_gltf(UAL)
    clips = {a.name: a for a in bpy.data.actions if a.name in CLIPS}
    missing = set(CLIPS) - set(clips)
    if missing:
        raise SystemExit(f"UAL is missing clips: {missing}")
    for a in clips.values():
        a.use_fake_user = True
    for o in lib:
        bpy.data.objects.remove(o, do_unlink=True)

    body = import_gltf(files[0])
    arm = next(o for o in body if o.type == 'ARMATURE')
    for extra in files[1:]:
        objs = import_gltf(extra)
        # Re-skin hair/eyebrows onto the body's armature (same bone names).
        for o in objs:
            if o.type == 'MESH':
                mw = o.matrix_world.copy()
                o.parent = arm
                o.matrix_world = mw
                for m in o.modifiers:
                    if m.type == 'ARMATURE':
                        m.object = arm
        for o in objs:
            if o.type != 'MESH':
                bpy.data.objects.remove(o, do_unlink=True)

    ad = arm.animation_data or arm.animation_data_create()
    for t in list(ad.nla_tracks):
        ad.nla_tracks.remove(t)
    ad.action = None
    for c in CLIPS:
        a = clips[c]
        track = ad.nla_tracks.new()
        track.name = c
        strip = track.strips.new(c, int(a.frame_range[0]), a)
        if hasattr(strip, "action_slot") and a.slots:
            strip.action_slot = a.slots[0]
    for a in list(bpy.data.actions):
        if a.name not in CLIPS:
            bpy.data.actions.remove(a)

    cap_textures(1024)
    bpy.ops.export_scene.gltf(filepath=OUT + f"characters/{name}.glb", export_format='GLB',
                              export_animation_mode='NLA_TRACKS', export_force_sampling=True,
                              export_image_format='AUTO')


def build_prop(name, src):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    import_gltf(PROPS + src + ".gltf")
    cap_textures(512)
    bpy.ops.export_scene.gltf(filepath=OUT + f"props/{name}.glb", export_format='GLB',
                              export_image_format='AUTO')


os.makedirs(OUT + "characters", exist_ok=True)
os.makedirs(OUT + "props", exist_ok=True)
for name, files in CHARACTERS.items():
    build_character(name, files)
for name, src in PROP_FILES.items():
    build_prop(name, src)
print("built", list(CHARACTERS), list(PROP_FILES))
