module Stub
  def save = 3
end
Widget.include Stub

module Steps
  def start = visit
end

module Visits
  def visit = 2
end
Screen.include Steps
Screen.prepend Visits
