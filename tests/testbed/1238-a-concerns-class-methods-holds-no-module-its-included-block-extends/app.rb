module Loud
  def m; end
end

module Tracked
  extend ActiveSupport::Concern

  included do
    extend Loud
  end

  module ClassMethods
    def m; end
  end
end

class Report
  include Tracked::ClassMethods
end

Report.new.m
