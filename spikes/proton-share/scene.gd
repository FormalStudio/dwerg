extends Node3D
# The same scene for a native Linux build, a Windows build under Proton and one on Windows.
# godot --path . --rendering-driver <vulkan|d3d12> -- <cpu|gpu> <seconds> <folder for frames.csv> [off]
# cpu: 6000 separate draws and 3000 moves a frame, small picture. gpu: few draws, heavy pixels.
# off: the same picture into a texture, with a window of 320x180 that shows nothing of it.
# gpu_ms and cpu_ms are the time Godot measured for the picture itself, a few frames back.
# Every four seconds eight objects get a shader nobody compiled before; those frames are marked.

const WARM := 5.0
var load := "cpu"
var seconds := 40.0
var folder := "."
var boxes: Array[MeshInstance3D] = []
var rows := PackedStringArray(["frame,ms,new_shaders,gpu_ms,cpu_ms"])
var last := 0
var start := 0
var shaders := 0
var fresh := 0
var camera := Camera3D.new()
var stage: Node = self
var timed: RID

func _ready() -> void:
	var words := OS.get_cmdline_user_args()
	if words.size() >= 3:
		load = words[0]
		seconds = float(words[1])
		folder = words[2]
	var picture: Viewport = get_viewport()
	if words.size() == 4:
		DisplayServer.window_set_mode(DisplayServer.WINDOW_MODE_WINDOWED)
		DisplayServer.window_set_size(Vector2i(320, 180))
		var off := SubViewport.new()
		off.size = Vector2i(2560, 1440)
		off.own_world_3d = true
		off.render_target_update_mode = SubViewport.UPDATE_ALWAYS
		add_child(off)
		stage = off
		picture = off
	timed = picture.get_viewport_rid()
	RenderingServer.viewport_set_measure_render_time(timed, true)
	seed(7)
	var e := Environment.new()
	e.background_mode = Environment.BG_COLOR
	e.background_color = Color(0.1, 0.12, 0.2)
	e.ambient_light_source = Environment.AMBIENT_SOURCE_COLOR
	e.ambient_light_color = Color.WHITE
	e.ambient_light_energy = 0.3
	if load == "gpu":
		e.ssao_enabled = true
		e.ssil_enabled = true
		e.ssr_enabled = true
		e.volumetric_fog_enabled = true
		picture.msaa_3d = Viewport.MSAA_4X
	else:
		picture.scaling_3d_scale = 0.5
	var world := WorldEnvironment.new()
	world.environment = e
	stage.add_child(world)
	var sun := DirectionalLight3D.new()
	sun.rotation = Vector3(-0.9, 0.5, 0)
	sun.shadow_enabled = true
	stage.add_child(sun)
	var meshes: Array[Mesh] = [BoxMesh.new(), SphereMesh.new(), TorusMesh.new(), CapsuleMesh.new()]
	var materials: Array[StandardMaterial3D] = []
	for i in 64:
		var m := StandardMaterial3D.new()
		m.albedo_color = Color.from_hsv(randf(), 0.6, 0.9)
		m.metallic = randf()
		m.roughness = randf()
		materials.append(m)
	var side := 78 if load == "cpu" else 24
	for i in side * side:
		var b := MeshInstance3D.new()
		b.mesh = meshes[i % 4]
		b.material_override = materials[randi() % 64]
		b.position = Vector3(i % side - side / 2.0, randf() * 3, i / side - side / 2.0) * 1.6
		stage.add_child(b)
		boxes.append(b)
	if load == "gpu":
		for i in 16:
			var o := OmniLight3D.new()
			o.position = Vector3(randf_range(-16, 16), 4, randf_range(-16, 16))
			o.omni_range = 12
			o.shadow_enabled = true
			stage.add_child(o)
	stage.add_child(camera)
	camera.far = 400
	start = Time.get_ticks_usec()
	last = start

func _process(_delta: float) -> void:
	var now := Time.get_ticks_usec()
	var t := (now - start) / 1e6 - WARM
	if t > 0:
		rows.append("%d,%.3f,%d,%.3f,%.3f" % [rows.size(), (now - last) / 1000.0, fresh,
				RenderingServer.viewport_get_measured_render_time_gpu(timed), RenderingServer.viewport_get_measured_render_time_cpu(timed)])
	last = now
	fresh = 0
	if t > seconds:
		var f := FileAccess.open(folder.path_join("frames.csv"), FileAccess.WRITE)
		f.store_string("\n".join(rows) + "\n")
		f.close()
		print("%s, %s, driver %s, %s" % [RenderingServer.get_video_adapter_name(), RenderingServer.get_current_rendering_driver_name(), RenderingServer.get_video_adapter_api_version(), DisplayServer.window_get_size()])
		get_tree().quit()
		return
	var reach := 50.0 if load == "cpu" else 18.0
	camera.look_at_from_position(Vector3(cos(t * 0.2) * reach, reach * 0.5, sin(t * 0.2) * reach), Vector3.ZERO)
	for i in mini(3000, boxes.size()):
		boxes[i].rotation = Vector3(t + i, t * 0.7, 0)
	if t > shaders * 4.0 + 2.0:
		for i in 8:
			boxes[shaders * 8 + i].material_override = _shader(shaders * 8 + i)
		shaders += 1
		fresh = 1

func _shader(n: int) -> ShaderMaterial:
	var code := "shader_type spatial;\nvoid fragment() {\n\tvec3 c = vec3(UV, %f);\n" % (n / 100.0)
	for i in 12 + n % 5:
		code += "\tc = fract(sin(c.zxy * %f + float(%d)) * 43.7);\n" % [1.0 + n + i, i]
	var s := Shader.new()
	s.code = code + "\tALBEDO = c;\n\tROUGHNESS = c.x;\n}\n"
	var m := ShaderMaterial.new()
	m.shader = s
	return m
