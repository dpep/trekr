# Record what Ruby *actually* dispatched, as a gold set for scoring `--def`.
#
#     cd <a bootable rails app>
#     bin/rails runner /path/to/trekr/script/trace_gold.rb
#
# Every accuracy claim this project has made so far came from a hand audit of a
# sample. This is the other kind of evidence: a TracePoint watches real
# execution and writes down, for each call site, which method Ruby resolved it
# to and where that method is defined. `script/gold.py` then asks trekr the
# same question and scores it against the truth.
#
# Environment:
#   TREKR_GOLD      output path      (default /tmp/trekr-gold.ndjson)
#   TREKR_EXERCISE  a .rb file to run under the trace. Without one, a default
#                   exercise walks the app's own ActiveRecord models — enough
#                   for a first gold set, and the reason pointing this at a
#                   bigger app is only a matter of writing a better exercise.
#   TREKR_MAX       stop after this many distinct call sites (default 20000)
#   TREKR_ONLY      record only call sites whose file matches this regexp —
#                   `\.(erb|rabl)\z` for a gold set of view templates. Rails
#                   compiles a template with its own path and line, so its
#                   frames name the template (DEC-523).

require "json"
require "set"

OUT      = ENV.fetch("TREKR_GOLD", "/tmp/trekr-gold.ndjson")
EXERCISE = ENV["TREKR_EXERCISE"]
MAX      = Integer(ENV.fetch("TREKR_MAX", "20000"))
ONLY     = ENV["TREKR_ONLY"]&.then { |pattern| Regexp.new(pattern) }
APP_ROOT = File.realpath(Dir.pwd)
SELF     = File.realpath(__FILE__)

seen  = Set.new
sites = []

# A call site is a (file, line) — Ruby's stack carries no column. The column is
# recovered by finding the method name on that line, and a line where the name
# appears more than once is dropped rather than guessed at: an ambiguous gold
# entry is worse than a missing one.
def column_of(path, line, name)
  source = (@lines ||= {})[path] ||= begin
    File.readlines(path, chomp: true)
  rescue StandardError
    []
  end
  text = source[line - 1] or return nil
  # Operators and `[]` are not written as words; only word-like names can be
  # located this way, so the rest are skipped.
  return nil unless name =~ /\A[a-zA-Z_]\w*[?!=]?\z/

  # A preceding `.` is the *common* case — `widget.price_cents` — so it must
  # not be excluded here. What must be is a name that is only part of a longer
  # identifier, or an ivar/global/symbol that merely shares the spelling.
  hits = text.enum_for(:scan, /(?<![\w:@$])#{Regexp.escape(name)}(?![\w?!:])/)
             .map { Regexp.last_match.begin(0) }
  return nil unless hits.size == 1

  hits.first + 1
end

# A `super` is recorded as a call of the method it is written in, so the name
# Ruby entered is not on the line — the keyword is. Only when the calling frame
# *is* a method of that name and the line holds exactly one `super`: anything
# looser would put the column on a token that dispatched something else.
def super_column_of(path, line, name, frame)
  return nil unless frame.base_label == name

  text = (@lines ||= {})[path]&.[](line - 1) or return nil
  hits = text.enum_for(:scan, /(?<![\w:@$.])super(?![\w?!])/).map { Regexp.last_match.begin(0) }
  return nil unless hits.size == 1

  hits.first + 1
end

def scope_of(path)
  return "app" if path.start_with?("#{APP_ROOT}/")
  return "gem" if path.include?("/gems/")

  "other"
end

trace = TracePoint.new(:call) do |tp|
  next if sites.size >= MAX

  # The frame that made this call. Inside the handler the stack reads
  # [0] this block, [1] the method being entered, [2] the call site — so the
  # call site is at a fixed offset and does *not* need to be searched for.
  # Searching for it by "first frame in another file" silently dropped every
  # call within one file, which is most of what a method body does.
  location = caller_locations(2, 1)&.first
  next unless location
  next if location.path == SELF

  caller_path = location.absolute_path || location.path
  next if caller_path.nil? || caller_path == SELF
  next if EXERCISE && caller_path == EXERCISE
  next if ONLY && !ONLY.match?(caller_path)

  key = [caller_path, location.lineno, tp.method_id]
  next unless seen.add?(key)

  # Where Ruby says the method really lives.
  #
  # `tp.path` and `tp.lineno` are, for a `:call` event, the location of the
  # method *being entered* — no lookup, no observer effect. Both alternatives
  # were tried and both were wrong:
  #
  #   * `tp.self.method(id)` re-resolves from the object, so a **prepended**
  #     module wins and the answer is a different file than the one running.
  #     It is also not free of consequence: an object that collects attributes
  #     through `method_missing` records an attribute called `method`, which
  #     measured discourse into an `unknown attribute 'method' for User`.
  #   * `tp.defined_class.instance_method(id)` re-resolves from the class, with
  #     the same prepend problem — 201 disagreements in a 200-event sample.
  #
  # Asking the event what it is already holding avoids resolving anything.
  definition = [tp.path, tp.lineno]
  next unless definition

  column = column_of(caller_path, location.lineno, tp.method_id.to_s)
  via_super = false
  unless column
    column = super_column_of(caller_path, location.lineno, tp.method_id.to_s, location)
    via_super = !column.nil?
  end
  next unless column

  sites << {
    "file" => caller_path,
    "line" => location.lineno,
    "col" => column,
    "method" => tp.method_id.to_s,
    # `defined_class` is Ruby's own answer to "whose method is this" — the
    # module the lookup landed in, which is what trekr's `owner` must match.
    "owner" => tp.defined_class.to_s,
    "def_file" => definition[0],
    "def_line" => definition[1],
    "scope" => scope_of(caller_path),
    "super" => via_super
  }
end

trace.enable

if EXERCISE
  load EXERCISE
else
  # Zeitwerk loads lazily, so without this the app has no models yet and the
  # trace watches an empty program.
  Rails.application.eager_load!

  # A default exercise: touch each model the app defines. Deliberately
  # read-mostly and wrapped, so a model that cannot be built does not end the
  # run — a partial gold set is still a gold set.
  ActiveRecord::Base.descendants.each do |model|
    next if model.abstract_class? || model.name.nil?

    begin
      model.column_names
      model.new
      model.all.limit(1).to_a
      model.reflect_on_all_associations.each { |a| model.new.public_send(a.name) rescue nil }
      model.defined_enums.each_key { |e| model.new.public_send("#{e}?") rescue nil }
    rescue StandardError
      next
    end
  end
end

trace.disable

File.open(OUT, "w") { |f| sites.each { |s| f.puts(JSON.generate(s)) } }
counts = sites.group_by { |s| s["scope"] }.transform_values(&:size)
warn "wrote #{sites.size} gold call sites to #{OUT} (#{counts.inspect})"
