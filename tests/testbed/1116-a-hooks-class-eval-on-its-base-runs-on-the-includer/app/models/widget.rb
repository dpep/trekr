module Tracked
  def self.included(base)
    base.class_eval { track_a }
    base.instance_eval do
      track_b
    end
    base.class_exec { track_c }
  end

  def self.own
    track_a
  end
end

class Widget
  def self.track_a; end
  def self.track_b; end
  def self.track_c; end
  include Tracked
end
