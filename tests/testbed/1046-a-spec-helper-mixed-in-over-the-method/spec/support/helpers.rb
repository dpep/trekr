module Bus
  module Tracking
    def publish(message) = super
  end

  extend Tracking
end

module Unsaved
  def save = :stubbed
end

Widget.prepend Unsaved

class Fake
  def save = :fake
end
