extends Node2D

@onready var hero: PetuniaSkeleton2D = $Hero

const WALK_SPEED := 36.0
var direction := 1.0


func _ready() -> void:
	print("animations: ", hero.get_animation_names())
	hero.animation_event.connect(_on_animation_event)
	hero.animation_finished.connect(func(name): print("finished: ", name))


func _process(delta: float) -> void:
	if hero.animation != "walk":
		return
	hero.position.x += direction * WALK_SPEED * delta
	if hero.position.x > 280.0 or hero.position.x < 40.0:
		direction = -direction
		hero.flip_h = direction < 0.0


func _unhandled_input(event: InputEvent) -> void:
	if event is InputEventKey and event.pressed and not event.echo:
		if event.keycode == KEY_SPACE:
			hero.animation = "idle" if hero.animation == "walk" else "walk"
		elif event.keycode == KEY_F:
			hero.pixel_snap = not hero.pixel_snap


func _on_animation_event(event_name: String, int_value: int, float_value: float, string_value: String) -> void:
	print("event %s int=%d float=%.2f string=%s" % [event_name, int_value, float_value, string_value])
