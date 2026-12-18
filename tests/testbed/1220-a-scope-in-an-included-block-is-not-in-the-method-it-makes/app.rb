module ActiveSupport
  module Concern
  end
end

class Record
  def self.scope(name, body) = name
end

module Status
  extend ActiveSupport::Concern

  included do
    scope :finished, -> { where(done: true) }
  end

  module ClassMethods
  end
end

class Batch < Record
  include Status
end

class Report
  extend Status::ClassMethods

  def self.scope(name) = name
end
