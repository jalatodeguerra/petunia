extends Node2D

# P2 gate demo: one mesh-deformed character, two outfits, the same rig the Bevy example plays.

@onready var pip: PetuniaSkeleton2D = $Pip
@onready var help: Label = $Help

# Pixels per second that match the walk cycle's stride, so the planted foot does not slide.
const WALK_SPEED := 17.5
var direction := 1.0
var show_hitbox := false


func _ready() -> void:
	print("animations: ", pip.get_animation_names())
	print("skins: ", pip.get_skin_names())
	print("hitboxes: ", pip.get_hitbox_names())
	pip.animation_event.connect(_on_animation_event)
	_update_help()


func _process(delta: float) -> void:
	if pip.animation == "walk":
		pip.position.x += direction * WALK_SPEED * delta
		if pip.position.x > 280.0 or pip.position.x < 40.0:
			direction = -direction
			pip.flip_h = direction < 0.0
	if show_hitbox:
		queue_redraw()


func _draw() -> void:
	if not show_hitbox:
		return
	var points := pip.get_hitbox_polygon("body")
	if points.size() < 3:
		return
	var moved := PackedVector2Array()
	for p in points:
		moved.append(p + pip.position)
	moved.append(moved[0])
	draw_polyline(moved, Color(1.0, 0.3, 0.3), 1.0)


func _unhandled_input(event: InputEvent) -> void:
	if event is InputEventKey and event.pressed and not event.echo:
		if event.keycode == KEY_1:
			pip.skin = "casual"
		elif event.keycode == KEY_2:
			pip.skin = "armor"
		elif event.keycode == KEY_SPACE:
			pip.animation = "idle" if pip.animation == "walk" else "walk"
		elif event.keycode == KEY_F:
			direction = -direction
			pip.flip_h = direction < 0.0
		elif event.keycode == KEY_H:
			show_hitbox = not show_hitbox
			queue_redraw()
		_update_help()


func _update_help() -> void:
	var skins := ", ".join(pip.get_active_skins())
	help.text = "1 / 2: outfit (%s)    Space: walk / idle (%s)\nF: flip    H: hitbox (%s)" % [skins, pip.animation, "on" if show_hitbox else "off"]


func _on_animation_event(event_name: String, int_value: int, float_value: float, string_value: String) -> void:
	print("event %s int=%d float=%.2f string=%s" % [event_name, int_value, float_value, string_value])
