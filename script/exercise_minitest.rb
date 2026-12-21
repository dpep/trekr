# Run a Minitest suite under the trace, as exercise_rspec.rb runs an RSpec one:
# Rails' own components test this way.
#
#     cd ~/rails && ARCONN=sqlite3 TREKR_LIBS="activerecord/lib activerecord/test" \
#       TREKR_TESTS="activerecord/test/cases/**/*_test.rb" TREKR_EXERCISE=…/exercise_minitest.rb \
#       bundle exec ruby …/trace_gold.rb
#
# `TREKR_LIBS` joins the load path (Rake::TestTask's `libs`); `TREKR_TESTS` is
# one or more globs, and `TREKR_REJECT` a regexp of files to leave out.

require "minitest"

# Each test file requires an autorun that would run the suite again at exit,
# after the trace has stopped.
Minitest.class_variable_set(:@@installed_at_exit, true)

ENV.fetch("TREKR_LIBS", "").split.each { |lib| $LOAD_PATH.unshift(File.expand_path(lib)) }
reject = ENV["TREKR_REJECT"]&.then { |pattern| Regexp.new(pattern) }
files = ENV.fetch("TREKR_TESTS").split.flat_map { |glob| Dir.glob(glob) }.sort
files.reject! { |file| reject.match?(file) } if reject
files.each { |file| require File.expand_path(file) }

passed = Minitest.run(ENV.fetch("TESTOPTS", "").split)
# A red suite still dispatched everything it ran; say so rather than stop.
warn "exercise_minitest: the suite did not pass" unless passed
