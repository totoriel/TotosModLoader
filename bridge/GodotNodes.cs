using System;
using System.Collections.Generic;
using System.Linq;
using TMPro;
using UnityEngine;
using UnityEngine.Tilemaps;
using UnityEngine.UI;

namespace TotosModLoader.LiveEditor
{
    /// <summary>
    /// The game's objects the way a Godot project has them. Each object is one node with
    /// one type, from what it mainly is (a Sprite2D, a Label, a Button, a body…); its other
    /// parts (a collider, a sound, an animation…) are child nodes, as Godot scenes put a
    /// CollisionShape2D under a body; and the game's own code on it is its script. The
    /// launcher shows this; changes still go to the Unity components underneath.
    /// </summary>
    internal static class GodotNodes
    {
        /// <summary>The node's Godot type.</summary>
        public static string TypeOf(GameObject go) => Describe(go).Type;

        public sealed class Node
        {
            public string Type;
            /// <summary>Components the node itself shows (the transform, what decided its type…).</summary>
            public readonly List<Component> Own = new List<Component>();
            /// <summary>Child nodes made of the object's other components: (Godot type, component).</summary>
            public readonly List<(string Type, Component Component)> Parts = new List<(string, Component)>();
            /// <summary>The game's own code on the object.</summary>
            public readonly List<Component> Scripts = new List<Component>();
        }

        public static Node Describe(GameObject go)
        {
            var node = new Node();
            var all = go.GetComponents<Component>().Where(c => c != null).ToList();
            bool ui = go.transform is RectTransform;
            node.Type = ui ? UiType(go, all) : WorldType(all);
            foreach (var c in all)
            {
                if (IsOwn(node.Type, c))
                {
                    node.Own.Add(c);
                }
                else if (PartType(c) is string part)
                {
                    node.Parts.Add((part, c));
                }
                else if (IsScript(c))
                {
                    node.Scripts.Add(c);
                }
                else
                {
                    // Plumbing (CanvasRenderer, MeshFilter…): shown with the node.
                    node.Own.Add(c);
                }
            }
            return node;
        }

        /// <summary>What the tree and inspector need: type, parts (as child nodes) and scripts.</summary>
        public static Dictionary<string, object> Json(GameObject go)
        {
            var node = Describe(go);
            int Index(Component c)
            {
                // Which one of its type on the object, as the inspector counts them.
                int n = 0;
                foreach (var other in go.GetComponents(c.GetType()))
                {
                    if (other == c)
                    {
                        return n;
                    }
                    if (other.GetType() == c.GetType())
                    {
                        n++;
                    }
                }
                return 0;
            }
            object Ref(Component c) => new Dictionary<string, object>
            {
                ["full"] = Inspector.TypeName(c.GetType()),
                ["index"] = Index(c),
            };
            return new Dictionary<string, object>
            {
                ["type"] = node.Type,
                ["own"] = node.Own.Select(Ref).ToList(),
                ["parts"] = node.Parts.Select(p =>
                {
                    var entry = (Dictionary<string, object>)Ref(p.Component);
                    entry["type"] = p.Type;
                    entry["enabled"] = Enabled(p.Component);
                    return (object)entry;
                }).ToList(),
                ["scripts"] = node.Scripts.Select(s =>
                {
                    var entry = (Dictionary<string, object>)Ref(s);
                    entry["name"] = ScriptName(s);
                    return (object)entry;
                }).ToList(),
            };
        }

        private static object Enabled(Component c) => c switch
        {
            Behaviour b => b.enabled,
            Renderer r => r.enabled,
            _ => null,
        };

        private static string ScriptName(Component c)
        {
            var type = c.GetType();
            if (type.Name == "PlayMakerFSM")
            {
                // State machines are named for what they do.
                var name = type.GetProperty("FsmName")?.GetValue(c, null) as string;
                return string.IsNullOrEmpty(name) ? "PlayMakerFSM" : "FSM: " + name;
            }
            return type.Name;
        }

        // --- The node's own type ---

        private static string UiType(GameObject go, List<Component> all)
        {
            if (all.OfType<Canvas>().Any(c => c.isRootCanvas || c.overrideSorting))
            {
                return "CanvasLayer";
            }
            string best = "Control";
            int rank = 0;
            foreach (var c in all)
            {
                (string type, int score) = c switch
                {
                    Button _ => ("Button", 9),
                    Toggle _ => ("CheckBox", 9),
                    Slider s => (s.direction == Slider.Direction.TopToBottom || s.direction == Slider.Direction.BottomToTop ? "VSlider" : "HSlider", 9),
                    Scrollbar _ => ("ScrollBar", 9),
                    InputField _ => ("LineEdit", 9),
                    TMP_InputField _ => ("LineEdit", 9),
                    Dropdown _ => ("OptionButton", 9),
                    TMP_Dropdown _ => ("OptionButton", 9),
                    Selectable _ => ("BaseButton", 8),
                    ScrollRect _ => ("ScrollContainer", 7),
                    Text _ => ("Label", 6),
                    TMP_Text _ => ("Label", 6),
                    RawImage _ => ("TextureRect", 5),
                    Image image => (image.sprite != null ? "TextureRect" : "ColorRect", 5),
                    GridLayoutGroup _ => ("GridContainer", 4),
                    HorizontalLayoutGroup _ => ("HBoxContainer", 4),
                    VerticalLayoutGroup _ => ("VBoxContainer", 4),
                    _ => (null, 0),
                };
                if (type != null && score > rank)
                {
                    best = type;
                    rank = score;
                }
            }
            return best;
        }

        private static string WorldType(List<Component> all)
        {
            var body = all.OfType<Rigidbody2D>().FirstOrDefault();
            if (body != null)
            {
                return body.bodyType == RigidbodyType2D.Dynamic ? "RigidBody2D"
                    : body.bodyType == RigidbodyType2D.Kinematic ? "CharacterBody2D"
                    : "StaticBody2D";
            }
            var colliders = all.OfType<Collider2D>().ToList();
            bool drawn = all.Any(c => c is Renderer && !(c is ParticleSystemRenderer));
            if (colliders.Count > 0 && !drawn)
            {
                return colliders.All(c => c.isTrigger) ? "Area2D" : "StaticBody2D";
            }
            foreach (var c in all)
            {
                switch (c)
                {
                    case Camera _:
                        return "Camera2D";
                    case SpriteRenderer _:
                        return "Sprite2D";
                    case TilemapRenderer _:
                        return "TileMapLayer";
                    case TextMeshPro _:
                    case TextMesh _:
                        return "Label";
                    case LineRenderer _:
                    case TrailRenderer _:
                        return "Line2D";
                }
                switch (c.GetType().Name)
                {
                    case "tk2dSpriteAnimator":
                        return "AnimatedSprite2D";
                    case "tk2dSprite":
                    case "tk2dSlicedSprite":
                    case "tk2dTiledSprite":
                    case "tk2dClippedSprite":
                        return "Sprite2D";
                }
            }
            if (all.Any(c => c is ParticleSystem))
            {
                return "GPUParticles2D";
            }
            if (all.Any(c => c is MeshRenderer))
            {
                return "MeshInstance2D";
            }
            if (all.Any(c => c is AudioSource))
            {
                return "AudioStreamPlayer2D";
            }
            if (all.Any(c => c is Light))
            {
                return "PointLight2D";
            }
            if (colliders.Count > 0)
            {
                return colliders.All(c => c.isTrigger) ? "Area2D" : "StaticBody2D";
            }
            return "Node2D";
        }

        /// <summary>Whether a component is part of the node itself (rather than a child node or a script).</summary>
        private static bool IsOwn(string type, Component c)
        {
            switch (c)
            {
                case Transform _:
                case CanvasRenderer _:
                case MeshFilter _:
                case LayoutElement _:
                case ContentSizeFitter _:
                case CanvasGroup _:
                case Mask _:
                case RectMask2D _:
                    return true;
                case Canvas _:
                case CanvasScaler _:
                case GraphicRaycaster _:
                    return type == "CanvasLayer";
                case Rigidbody2D _:
                    return type.EndsWith("Body2D", StringComparison.Ordinal);
                case Collider2D _:
                    // A collider is a node of its own (CollisionShape2D) under a body or area.
                    return false;
                case Selectable _:
                case ScrollRect _:
                    return true;
                case Text _:
                case TMP_Text _:
                    return type == "Label" || type == "Button" || type == "BaseButton";
                case Graphic _:
                    // A button's background, a label's text, a picture.
                    return type != "CanvasLayer" && type != "Control" && !type.EndsWith("Container", StringComparison.Ordinal);
                case LayoutGroup _:
                    return type.EndsWith("Container", StringComparison.Ordinal);
                case Camera _:
                    return type == "Camera2D";
                case SpriteRenderer _:
                    return type == "Sprite2D";
                case TilemapRenderer _:
                case Tilemap _:
                    return type == "TileMapLayer";
                case LineRenderer _:
                case TrailRenderer _:
                    return type == "Line2D";
                case ParticleSystem _:
                case ParticleSystemRenderer _:
                    return type == "GPUParticles2D";
                case MeshRenderer _:
                    return type == "MeshInstance2D" || type == "Sprite2D" || type == "AnimatedSprite2D" || type == "Label";
                case AudioSource _:
                    return type == "AudioStreamPlayer2D";
                case Light _:
                    return type == "PointLight2D";
            }
            switch (c.GetType().Name)
            {
                case "tk2dSprite":
                case "tk2dSlicedSprite":
                case "tk2dTiledSprite":
                case "tk2dClippedSprite":
                case "tk2dSpriteAnimator":
                    return type == "Sprite2D" || type == "AnimatedSprite2D";
            }
            return false;
        }

        /// <summary>The Godot type a component is as a child node, or null if it isn't one.</summary>
        private static string PartType(Component c)
        {
            switch (c)
            {
                case BoxCollider2D _:
                case CircleCollider2D _:
                case CapsuleCollider2D _:
                    return "CollisionShape2D";
                case Collider2D _:
                    return "CollisionPolygon2D";
                case Joint2D _:
                    return "PinJoint2D";
                case SpriteRenderer _:
                    return "Sprite2D";
                case TilemapRenderer _:
                    return "TileMapLayer";
                case MeshRenderer _:
                    return "MeshInstance2D";
                case ParticleSystem _:
                    return "GPUParticles2D";
                case AudioSource _:
                    return "AudioStreamPlayer2D";
                case Animator _:
                case Animation _:
                    return "AnimationPlayer";
                case Camera _:
                    return "Camera2D";
                case Light _:
                    return "PointLight2D";
                case LineRenderer _:
                case TrailRenderer _:
                    return "Line2D";
                case Rigidbody2D _:
                    return "RigidBody2D";
                case Text _:
                case TMP_Text _:
                    return "Label";
                case Image image:
                    return image.sprite != null ? "TextureRect" : "ColorRect";
                case RawImage _:
                    return "TextureRect";
            }
            switch (c.GetType().Name)
            {
                case "tk2dSpriteAnimator":
                    return "AnimatedSprite2D";
                case "tk2dSprite":
                    return "Sprite2D";
            }
            return null;
        }

        /// <summary>The game's own code (not Unity's, nor its interface or text kit).</summary>
        private static bool IsScript(Component c)
        {
            if (!(c is MonoBehaviour))
            {
                return false;
            }
            string ns = c.GetType().Namespace ?? "";
            return !ns.StartsWith("UnityEngine", StringComparison.Ordinal) && ns != "TMPro";
        }
    }
}
